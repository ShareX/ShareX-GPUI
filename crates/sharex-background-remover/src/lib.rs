//! The Background remover's model runner (`ShareX.Tools/Tools/BackgroundRemover/BackgroundRemovalService`): an ONNX
//! matting model the user put in the models folder turns an image into a mask, which becomes the image's alpha. The
//! model runs on the GPU (DirectML on Windows, on the adapter with the most dedicated video memory) or the CPU; Auto
//! tries the GPU and falls back to the CPU. One session is kept, for the last model and device.
//!
//! No window here; the window runs [`Service::remove_background`] off the UI thread.

mod pixels;
mod sys;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use anyhow::{anyhow, bail};
use image::RgbaImage;
use ort::session::Session;
use ort::value::Tensor;
use sharex_l10n::{tools as t, tr};

use pixels::Premul;

/// The largest model input prepared, in pixels: background removal models take 1024 x 1024 or so, and the input is
/// held several times over (premultiplied, resized, as a tensor) in floats.
const MAX_INPUT_PIXELS: usize = 8192 * 8192;

/// A model file in the models folder (`BackgroundRemovalModel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub path: PathBuf,
    pub file_name: String,
    pub file_size: u64,
}

impl Model {
    /// `DisplayName`: "name.onnx (168.9 MB)".
    pub fn display_name(&self) -> String {
        format!("{} ({})", self.file_name, format_file_size(self.file_size))
    }

    /// The `.onnx` files in the folder, by name (`RefreshModels`); the folder is created when it is missing.
    pub fn list(folder: &Path) -> std::io::Result<Vec<Model>> {
        std::fs::create_dir_all(folder)?;
        let mut models = Vec::new();
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("onnx")) {
                continue;
            }
            // Follows links, as a model is large enough to keep elsewhere; a dangling one is left out.
            let Ok(metadata) = std::fs::metadata(&path) else { continue };
            if metadata.is_file() {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                models.push(Model { path, file_name, file_size: metadata.len() });
            }
        }
        models.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()).then_with(|| a.file_name.cmp(&b.file_name)));
        Ok(models)
    }
}

/// `FormatFileSize`: B, KB, MB or GB by 1024, whole bytes, else up to one decimal.
pub fn format_file_size(size: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = size as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{value:.0} {}", UNITS[unit]);
    }
    let text = format!("{value:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", UNITS[unit])
}

/// `BackgroundRemovalDevice`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Device {
    #[default]
    Auto,
    GPU,
    CPU,
}

impl Device {
    pub const ALL: [Device; 3] = [Device::Auto, Device::GPU, Device::CPU];

    pub fn name(self) -> &'static str {
        match self {
            Device::Auto => "Auto",
            Device::GPU => "GPU",
            Device::CPU => "CPU",
        }
    }

    pub fn from_name(name: &str) -> Option<Device> {
        Device::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// `BackgroundRemovalResult`: the cut-out image and what it took.
#[derive(Debug)]
pub struct Removal {
    pub image: RgbaImage,
    pub session_cached: bool,
    /// Where it ran: the GPU adapter's name, "CPU", or "CPU (GPU unavailable)".
    pub execution_device: String,
    pub session_setup_ms: u128,
    pub preprocessing_ms: u128,
    pub inference_ms: u128,
    pub postprocessing_ms: u128,
}

#[derive(Clone, PartialEq, Eq)]
struct SessionKey {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    device: Device,
}

struct Cached {
    key: SessionKey,
    session: Session,
    device: String,
}

/// `BackgroundRemovalService`: one session, for the last model file (as it is on disk) and device.
#[derive(Default)]
pub struct Service {
    cache: Mutex<Option<Cached>>,
}

impl Service {
    pub fn new() -> Self {
        Self::default()
    }

    /// `RemoveBackground`. Blocks while the session loads and the model runs, so call it off the UI thread; one runs at
    /// a time.
    pub fn remove_background(&self, source: &RgbaImage, model: &Model, device: Device) -> anyhow::Result<Removal> {
        if source.width() == 0 || source.height() == 0 {
            bail!("Selected image is empty.");
        }
        if !model.path.is_file() {
            bail!("{}", tr(t::BackgroundRemovalService_Model_missing));
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let setup = Instant::now();
        let metadata = std::fs::metadata(&model.path)?;
        let path = std::fs::canonicalize(&model.path).unwrap_or_else(|_| model.path.clone());
        let key = SessionKey { path, size: metadata.len(), modified: metadata.modified().ok(), device };
        let session_cached = cache.as_ref().is_some_and(|c| c.key == key);
        if !session_cached {
            // Forget the old session first, so a failed creation cannot leave it cached.
            *cache = None;
            let (session, device_name) = create_session(&model.path, device)?;
            *cache = Some(Cached { key, session, device: device_name });
        }
        let cached = cache.as_mut().expect("created above");
        let session_setup_ms = setup.elapsed().as_millis();
        let mut removal = run_model(&mut cached.session, source)?;
        removal.session_cached = session_cached;
        removal.execution_device = cached.device.clone();
        removal.session_setup_ms = session_setup_ms;
        Ok(removal)
    }

    /// Drops the session, after a run in progress. Takes 330 to 460 ms on the GPU or the CPU (measured, RTX 4080), so
    /// call it off the UI thread. The GPU driver, Direct3D 12 and DirectML it loaded stay loaded (about 270 MB of
    /// private memory, measured); ONNX Runtime can't be unloaded from a process.
    pub fn unload(&self) {
        let cached = self.cache.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(cached);
    }
}

/// `CreateSession`: Auto tries the GPU and falls back to the CPU.
fn create_session(path: &Path, device: Device) -> anyhow::Result<(Session, String)> {
    let environment = sharex_onnx::environment()?;
    let cpu = || -> anyhow::Result<Session> { Ok(Session::builder(environment)?.commit_from_file(path)?) };
    match device {
        Device::CPU => Ok((cpu()?, "CPU".to_owned())),
        Device::GPU => sys::gpu_session(environment, path),
        Device::Auto => match sys::gpu_session(environment, path) {
            Ok(result) => Ok(result),
            Err(e) => {
                log::info!("background removal: GPU unavailable ({e:#}), using the CPU");
                Ok((cpu()?, "CPU (GPU unavailable)".to_owned()))
            }
        },
    }
}

/// A model that isn't one for background removal: the message for the user, with what is wrong with it for the log.
fn unusable_model(why: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{why}").context(tr(t::BackgroundRemovalService_Model_unusable))
}

/// `RunModel`.
fn run_model(session: &mut Session, source: &RgbaImage) -> anyhow::Result<Removal> {
    let input = session.inputs().first().ok_or_else(|| unusable_model("it has no input tensor"))?;
    let dimensions: Vec<i64> = input.dtype().tensor_shape().map(|s| s.iter().copied().collect()).unwrap_or_default();
    let (width, height, channels_last) = pixels::input_shape(&dimensions);
    // A model in the models folder may declare any input size; one no real model has would be allocated as it is,
    // several times over, and abort the app instead of failing the removal.
    if width.saturating_mul(height) > MAX_INPUT_PIXELS {
        return Err(unusable_model(format_args!("it asks for an input of {width} x {height} pixels")));
    }

    let phase = Instant::now();
    let premul = Premul::from_rgba(source);
    let input = pixels::resize(&premul, width, height);
    let tensor = pixels::input_tensor(&input, channels_last);
    let shape = if channels_last { [1, height, width, 3] } else { [1, 3, height, width] };
    let tensor = Tensor::from_array((shape, tensor))?;
    let preprocessing_ms = phase.elapsed().as_millis();

    let phase = Instant::now();
    let outputs = session.run(ort::inputs![tensor])?;
    let output = outputs.values().next().ok_or_else(|| unusable_model("it returned no output tensor"))?;
    let (shape, values) = output.try_extract_tensor::<f32>().map_err(unusable_model)?;
    let inference_ms = phase.elapsed().as_millis();

    let phase = Instant::now();
    let (mask_width, mask_height) = pixels::output_size(shape);
    if mask_width <= 0 || mask_height <= 0 {
        return Err(unusable_model(format_args!("it returned a mask of {mask_width} x {mask_height} pixels")));
    }
    let (mask_width, mask_height) = (mask_width as usize, mask_height as usize);
    let count = mask_width * mask_height;
    if values.len() < count {
        return Err(unusable_model("it returned an incomplete mask"));
    }
    let mask = Premul::from_alpha(mask_width, mask_height, &pixels::mask_alpha(&values[..count]));
    let mask = pixels::resize(&mask, premul.width, premul.height);
    let image = pixels::apply_mask(&premul, &mask);
    let postprocessing_ms = phase.elapsed().as_millis();

    Ok(Removal { image, session_cached: false, execution_device: String::new(), session_setup_ms: 0, preprocessing_ms, inference_ms, postprocessing_ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_sizes_read_as_in_the_csharp_list() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(1024), "1 KB");
        assert_eq!(format_file_size(1536), "1.5 KB");
        assert_eq!(format_file_size(176_000_000), "167.8 MB");
        assert_eq!(format_file_size(3 * 1024 * 1024 * 1024 * 1024), "3072 GB");
    }

    #[test]
    fn models_are_the_onnx_files_by_name() {
        let folder = sharex_test_support::temp_path("bg-models");
        assert!(Model::list(&folder).unwrap().is_empty());
        assert!(folder.is_dir());
        std::fs::write(folder.join("b.onnx"), [0u8; 3]).unwrap();
        std::fs::write(folder.join("A.ONNX"), [0u8; 2048]).unwrap();
        std::fs::write(folder.join("readme.txt"), b"x").unwrap();
        std::fs::create_dir(folder.join("dir.onnx")).unwrap();
        let models = Model::list(&folder).unwrap();
        let names: Vec<String> = models.iter().map(Model::display_name).collect();
        assert_eq!(names, ["A.ONNX (2 KB)", "b.onnx (3 B)"]);
    }

    #[test]
    fn a_missing_model_or_empty_image_says_so() {
        let service = Service::new();
        let model = Model { path: std::env::temp_dir().join("sharex-no-such-model.onnx"), file_name: "x.onnx".into(), file_size: 0 };
        let image = RgbaImage::new(4, 4);
        assert_eq!(service.remove_background(&image, &model, Device::CPU).unwrap_err().to_string(), tr(t::BackgroundRemovalService_Model_missing));
        assert_eq!(service.remove_background(&RgbaImage::new(0, 0), &model, Device::CPU).unwrap_err().to_string(), "Selected image is empty.");
        // Nothing loaded: nothing to drop.
        service.unload();
    }

    #[test]
    fn devices_keep_their_csharp_names() {
        for d in Device::ALL {
            assert_eq!(Device::from_name(d.name()), Some(d));
        }
        assert_eq!(Device::from_name("TPU"), None);
    }
}
