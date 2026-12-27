//! The script models for the tests. They are not in the repository or the packages: the pinned files are downloaded
//! once into the user's cache, as the build scripts keep their libraries, and checked against their SHA-256 each time.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sharex_ocr::{DOWNLOADABLE_MODELS, OcrEngine};

#[allow(dead_code)]
mod pinned {
    include!("../../../pinned_download.rs");

    pub fn folder() -> PathBuf {
        cache_dir("ocr-models", "SHAREX_OCR_MODELS_CACHE")
    }

    pub fn fetch(what: &str, url: &str, sha256_hex: &str, path: &Path) {
        checked_download(what, url, sha256_hex, path, false).unwrap_or_else(|e| panic!("{what}: {e}"));
    }
}

/// A models folder holding the downloadable models.
pub fn script_models_folder() -> PathBuf {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = pinned::folder();
            for model in DOWNLOADABLE_MODELS {
                for file in &model.files {
                    pinned::fetch(model.name, &model.url(file), file.sha256, &folder.join(model.name).join(file.name));
                }
            }
            folder
        })
        .clone()
}

pub fn engine_with_script_models() -> OcrEngine {
    let mut engine = OcrEngine::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("models")).unwrap();
    engine.add_script_models(&script_models_folder());
    engine
}
