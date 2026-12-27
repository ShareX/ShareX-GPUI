//! Offline OCR with the PaddleOCR PP-OCRv6 models (`ShareX.OCR`): a detection model finds the text lines and a
//! recognition model reads each one. It reads Latin, Chinese and Japanese; lines in a script it has no letters for are
//! read by that script's own model ([`scripts`]) when it is there, so there is no language to choose. Those models are
//! downloaded by the user ([`DownloadableModel`]). All run on ONNX Runtime on the
//! CPU, as the C# engine does (it ships the DirectML build but adds no execution provider).
//!
//! No window here: the OCR tool and the OCR after capture task use [`recognize`] off the UI thread.

mod config;
mod detector;
mod downloads;
mod geometry;
mod recognizer;
mod result;
mod scripts;
mod sys;
mod tensor;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::bail;
use image::RgbaImage;

pub use downloads::{CYRILLIC_MODEL, DOWNLOADABLE_MODELS, DownloadableModel, KOREAN_MODEL, ModelFile};
pub use geometry::{Point, Rect};
pub use result::{OcrResult, OcrTextLine, OcrTextRegion};

use detector::TextDetector;
use recognizer::{Reading, TextRecognizer};
use scripts::ScriptModel;
use tensor::BgrImage;

/// Models in the order they are preferred, the biggest and most accurate first. The small models ship with ShareX; a
/// user who downloads the medium models into the models folder gets them instead. The tiny models are used only when
/// the small ones have been removed. Detection and recognition are picked separately, so either one can be replaced on
/// its own.
const DETECTION_MODEL_NAMES: [&str; 3] = ["PP-OCRv6_medium_det", "PP-OCRv6_small_det", "PP-OCRv6_tiny_det"];
const RECOGNITION_MODEL_NAMES: [&str; 3] = ["PP-OCRv6_medium_rec", "PP-OCRv6_small_rec", "PP-OCRv6_tiny_rec"];
const BUILT_IN_DETECTION_MODEL_NAME: &str = "PP-OCRv6_small_det";
const BUILT_IN_RECOGNITION_MODEL_NAME: &str = "PP-OCRv6_small_rec";

/// Hugging Face names the ONNX downloads with this suffix, so a folder copied from there as-is is found too.
const DOWNLOAD_FOLDER_SUFFIX: &str = "_onnx";

/// The model and its configuration in each model folder.
pub(crate) const MODEL_FILE_NAME: &str = "inference.onnx";
pub(crate) const CONFIG_FILE_NAME: &str = "inference.yml";

/// Recognized text below this confidence is usually an icon or noise read as characters.
pub const DEFAULT_MIN_SCORE: f32 = 0.5;

pub struct OcrEngine {
    detector: TextDetector,
    recognizer: TextRecognizer,
    script_models: Vec<ScriptModel>,
    detection_model_folder: PathBuf,
}

impl OcrEngine {
    /// The models ship next to the application under this folder (`Contents/Resources/Models` inside a macOS `.app`
    /// bundle).
    pub fn default_models_folder() -> PathBuf {
        sys::default_models_folder()
    }

    pub fn new(models_folder: &Path) -> anyhow::Result<Self> {
        let environment = sharex_onnx::environment()?;
        let detection_model_folder = find_model_folder(models_folder, &DETECTION_MODEL_NAMES, BUILT_IN_DETECTION_MODEL_NAME);
        let recognition_model_folder = find_model_folder(models_folder, &RECOGNITION_MODEL_NAMES, BUILT_IN_RECOGNITION_MODEL_NAME);
        let detector = TextDetector::new(environment, &detection_model_folder)?;
        let recognizer = TextRecognizer::new(environment, &recognition_model_folder)?;
        Ok(Self { detector, recognizer, script_models: ScriptModel::installed(models_folder), detection_model_folder })
    }

    /// The folder of the detection model in use.
    pub fn detection_model_folder(&self) -> &Path {
        &self.detection_model_folder
    }

    /// Adds the script models of another models folder, for the scripts that have none yet, such as ones downloaded
    /// since the engine was made.
    pub fn add_script_models(&mut self, models_folder: &Path) {
        scripts::add_installed(&mut self.script_models, models_folder);
    }

    pub fn recognize(&mut self, image: &RgbaImage, min_score: f32) -> anyhow::Result<OcrResult> {
        self.recognize_trusting(image, min_score, None)
    }

    /// As [`recognize`](Self::recognize), for a picture the user says is in the language of `trusted`: that model reads
    /// every line, not only the ones where text may have been missed. It is an error when it can't be used, also when it
    /// failed before (it is tried again, as its files may have been replaced).
    pub fn recognize_trusting(
        &mut self,
        image: &RgbaImage,
        min_score: f32,
        trusted: Option<&DownloadableModel>,
    ) -> anyhow::Result<OcrResult> {
        if image.width() == 0 || image.height() == 0 {
            return Ok(OcrResult::default());
        }
        let source = tensor::to_opaque_bgr(image);
        let boxes = self.detector.detect(&source)?;
        if boxes.is_empty() {
            return Ok(OcrResult::default());
        }
        let mut readings = self.recognizer.recognize(&source, &boxes)?;
        self.read_other_scripts(&source, &boxes, &mut readings, trusted)?;
        let may_miss_text = readings.iter().any(Reading::may_miss_text);
        let regions = boxes
            .into_iter()
            .zip(readings)
            .filter_map(|(points, reading)| {
                let (text, score) = (reading.text(), reading.score());
                let text = text.trim();
                (!text.is_empty() && score >= min_score).then(|| OcrTextRegion::new(points, text.to_owned(), score))
            })
            .collect();
        Ok(OcrResult { may_miss_text, ..OcrResult::new(regions) })
    }

    /// Reads the lines the main model may have missed text in with the models of the other scripts, until nothing is
    /// missed. The `trusted` model goes first and reads every line. Another model that fails is not used again: the text
    /// read without it is still worth having.
    fn read_other_scripts(
        &mut self,
        source: &BgrImage,
        boxes: &[[Point; 4]],
        readings: &mut [Reading],
        trusted: Option<&DownloadableModel>,
    ) -> anyhow::Result<()> {
        let mut changed = vec![false; readings.len()];
        let is_trusted = |model: &ScriptModel| trusted.is_some_and(|trusted| trusted.name == model.name());
        if let Some(trusted) = trusted
            && !self.script_models.iter().any(&is_trusted)
        {
            bail!("the {} text recognition model is not installed", trusted.name);
        }
        let mut models: Vec<&mut ScriptModel> =
            self.script_models.iter_mut().filter(|model| !model.failed || is_trusted(model)).collect();
        models.sort_by_key(|model| !is_trusted(model));
        for model in models {
            let every_line = is_trusted(model);
            let missed: Vec<usize> = (0..readings.len()).filter(|&i| every_line || readings[i].may_miss_text()).collect();
            if missed.is_empty() {
                continue;
            }
            let missed_boxes: Vec<[Point; 4]> = missed.iter().map(|&i| boxes[i]).collect();
            let found = sharex_onnx::environment()
                .and_then(|environment| model.recognizer(environment)?.recognize(source, &missed_boxes));
            match found {
                Ok(found) => {
                    model.failed = false;
                    for (i, reading) in missed.into_iter().zip(found) {
                        changed[i] |= model.fill_in(&mut readings[i], reading);
                    }
                }
                Err(e) => {
                    log::warn!("the {} text recognition model can't be used: {e:#}", model.name());
                    model.failed = true;
                    if every_line {
                        let folder = model.folder().display().to_string();
                        return Err(e.context(sharex_l10n::tr(sharex_l10n::tools::OCR_ChosenModelFailed).replace("{0}", &folder)));
                    }
                }
            }
        }
        // Only now: a word that a later model puts between two spaces needs both.
        for (reading, _) in readings.iter_mut().zip(changed).filter(|(_, changed)| *changed) {
            reading.join_spaces();
        }
        Ok(())
    }
}

/// The engine [`recognize`] uses, loaded on first use and kept while something holds it ([`EngineHold`]). The models
/// and ONNX Runtime's buffers take hundreds of MB, so it is freed as soon as nothing does; the C# app keeps it for the
/// life of the process. A failed load is tried again next time.
static SHARED: Mutex<Option<OcrEngine>> = Mutex::new(None);

/// How many [`EngineHold`]s there are. Its own lock, apart from the engine's, so dropping a hold never waits for a
/// recognition to finish.
static HOLDS: Mutex<usize> = Mutex::new(0);

/// Keeps the shared engine loaded while it lives, so recognizing the same image again (the OCR window does when its
/// options change) does not load the models each time. The engine is freed when the last hold is dropped and no
/// recognition is running. [`recognize`] holds it while it runs.
#[must_use = "the engine is freed when the hold is dropped"]
pub struct EngineHold(());

impl EngineHold {
    pub fn new() -> Self {
        *HOLDS.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Self(())
    }
}

impl Default for EngineHold {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EngineHold {
    fn drop(&mut self) {
        {
            let mut holds = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
            *holds -= 1;
            if *holds > 0 {
                return;
            }
        }
        // A recognition running now has a hold of its own and frees the engine when it ends, so a busy engine is left
        // to it instead of waiting here (this can run on the UI thread).
        let engine = match SHARED.try_lock() {
            Ok(mut shared) => take_unless_held(&mut shared),
            Err(std::sync::TryLockError::Poisoned(e)) => take_unless_held(&mut e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(engine) = engine {
            // Freeing hundreds of MB takes a moment; not on the caller's thread.
            let _ = std::thread::Builder::new().name("ocr-free".into()).spawn(move || drop(engine));
        }
    }
}

/// The engine, taken out to be freed, unless a hold was made since the count reached zero.
fn take_unless_held(shared: &mut Option<OcrEngine>) -> Option<OcrEngine> {
    if *HOLDS.lock().unwrap_or_else(|e| e.into_inner()) > 0 {
        return None;
    }
    shared.take()
}

/// Whether the shared engine is loaded now.
#[cfg(test)]
fn is_loaded() -> bool {
    SHARED.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Recognizes the text of an image with the shared engine, the models next to the application and the script models in
/// `downloaded_models`, including ones put there since the engine was loaded. Blocks while the
/// models load and the image is read, so call it off the UI thread. The engine is freed afterwards unless an
/// [`EngineHold`] keeps it.
pub fn recognize(image: &RgbaImage, downloaded_models: &Path) -> anyhow::Result<OcrResult> {
    recognize_with(&OcrEngine::default_models_folder(), downloaded_models, image, None)
}

/// [`recognize`] for a picture in the language of `trusted` ([`OcrEngine::recognize_trusting`]).
pub fn recognize_trusting(image: &RgbaImage, downloaded_models: &Path, trusted: &DownloadableModel) -> anyhow::Result<OcrResult> {
    recognize_with(&OcrEngine::default_models_folder(), downloaded_models, image, Some(trusted))
}

/// The downloadable models that neither the application's models folder nor `downloaded_models` has.
pub fn missing_models(downloaded_models: &Path) -> Vec<&'static DownloadableModel> {
    let folders = [OcrEngine::default_models_folder(), downloaded_models.to_path_buf()];
    DOWNLOADABLE_MODELS.into_iter().filter(|model| !folders.iter().any(|folder| model.is_installed(folder))).collect()
}

fn recognize_with(
    models_folder: &Path,
    downloaded_models: &Path,
    image: &RgbaImage,
    trusted: Option<&DownloadableModel>,
) -> anyhow::Result<OcrResult> {
    // Made before the engine's lock is taken and dropped after it is released (locals drop in reverse order).
    let _hold = EngineHold::new();
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if shared.is_none() {
        *shared = Some(OcrEngine::new(models_folder)?);
    }
    let engine = shared.as_mut().expect("loaded above");
    engine.add_script_models(downloaded_models);
    engine.recognize_trusting(image, DEFAULT_MIN_SCORE, trusted)
}

/// Returns the first model in the list that has both its files. When none does, the built-in one is returned, so
/// loading it reports that model as missing.
fn find_model_folder(models_folder: &Path, model_names: &[&str], built_in_model_name: &str) -> PathBuf {
    model_names
        .iter()
        .find_map(|name| installed_model_folder(models_folder, name))
        .unwrap_or_else(|| models_folder.join(built_in_model_name))
}

/// The folder of a model, when it has both its files.
pub(crate) fn installed_model_folder(models_folder: &Path, name: &str) -> Option<PathBuf> {
    [name.to_owned(), format!("{name}{DOWNLOAD_FOLDER_SUFFIX}")]
        .into_iter()
        .map(|folder_name| models_folder.join(folder_name))
        .find(|folder| folder.join(MODEL_FILE_NAME).is_file() && folder.join(CONFIG_FILE_NAME).is_file())
}

pub(crate) fn model_path(model_folder: &Path) -> anyhow::Result<PathBuf> {
    let path = model_folder.join(MODEL_FILE_NAME);
    if !path.is_file() {
        bail!("{}", sharex_l10n::tr(sharex_l10n::tools::OCR_ModelFileMissing));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_folder_prefers_the_bigger_model_and_download_names() {
        let root = sharex_test_support::temp_path("ocr-models");
        let make = |name: &str| {
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(MODEL_FILE_NAME), b"").unwrap();
            std::fs::write(folder.join(CONFIG_FILE_NAME), b"").unwrap();
        };
        assert_eq!(find_model_folder(&root, &DETECTION_MODEL_NAMES, BUILT_IN_DETECTION_MODEL_NAME), root.join("PP-OCRv6_small_det"));
        make("PP-OCRv6_tiny_det");
        assert_eq!(find_model_folder(&root, &DETECTION_MODEL_NAMES, BUILT_IN_DETECTION_MODEL_NAME), root.join("PP-OCRv6_tiny_det"));
        make("PP-OCRv6_small_det");
        assert_eq!(find_model_folder(&root, &DETECTION_MODEL_NAMES, BUILT_IN_DETECTION_MODEL_NAME), root.join("PP-OCRv6_small_det"));
        make("PP-OCRv6_medium_det_onnx");
        assert_eq!(find_model_folder(&root, &DETECTION_MODEL_NAMES, BUILT_IN_DETECTION_MODEL_NAME), root.join("PP-OCRv6_medium_det_onnx"));
        // Only one of the two files is not enough.
        std::fs::create_dir_all(root.join("PP-OCRv6_medium_rec")).unwrap();
        std::fs::write(root.join("PP-OCRv6_medium_rec").join(MODEL_FILE_NAME), b"").unwrap();
        assert_eq!(find_model_folder(&root, &RECOGNITION_MODEL_NAMES, BUILT_IN_RECOGNITION_MODEL_NAME), root.join("PP-OCRv6_small_rec"));
    }

    /// The only test that uses the shared engine, so no other one loads or frees it meanwhile.
    #[test]
    fn the_shared_engine_is_freed_when_nothing_holds_it() {
        let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
        let image = RgbaImage::from_pixel(32, 32, image::Rgba([255, 255, 255, 255]));
        // On its own, a recognition frees the engine when it ends.
        recognize_with(&models, &models, &image, None).unwrap();
        assert!(!is_loaded());
        // A hold keeps it for the next one, and the last hold frees it.
        let window = EngineHold::new();
        let other = EngineHold::new();
        recognize_with(&models, &models, &image, None).unwrap();
        assert!(is_loaded());
        drop(window);
        recognize_with(&models, &models, &image, None).unwrap();
        assert!(is_loaded());
        drop(other);
        assert!(!is_loaded());
        // A failed load leaves nothing loaded and no hold behind.
        let none = std::env::temp_dir().join("sharex-ocr-no-models");
        assert!(recognize_with(&none, &none, &image, None).is_err());
        assert!(!is_loaded());
        assert_eq!(*HOLDS.lock().unwrap(), 0);
    }

    #[test]
    fn missing_models_say_so() {
        let root = std::env::temp_dir().join("sharex-ocr-no-models");
        let error = OcrEngine::new(&root).err().expect("no models there").to_string();
        assert_eq!(error, "The OCR model configuration file is missing.");
    }
}
