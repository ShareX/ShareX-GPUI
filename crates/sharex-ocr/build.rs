//! Puts the PaddleOCR models next to the executables under `Models/`, where the C# app ships them
//! (`ShareX.OCR.csproj` copies `Models/**` to the output) and where `OcrEngine::default_models_folder` looks. The
//! models are read from this crate's `models/` folder. Packaging (zip, installer) takes the folder from there with the
//! executables.

use std::path::{Path, PathBuf};

const MODELS: [&str; 4] =
    ["PP-OCRv6_small_det", "PP-OCRv6_small_rec", "cyrillic_PP-OCRv5_mobile_rec", "korean_PP-OCRv5_mobile_rec"];
const FILES: [&str; 2] = ["inference.onnx", "inference.yml"];

include!("../profile_dirs.rs");

fn main() {
    let source = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("models");
    for model in MODELS {
        for file in FILES {
            println!("cargo:rerun-if-changed={}", source.join(model).join(file).display());
        }
    }
    for profile_dir in profile_dirs() {
        copy_models(&source, &profile_dir);
    }
}

fn copy_models(source: &Path, profile_dir: &Path) {
    for model in MODELS {
        let target = profile_dir.join("Models").join(model);
        // Copied again when the copies are deleted, not only when the originals change.
        for file in FILES {
            println!("cargo:rerun-if-changed={}", target.join(file).display());
        }
        if let Err(e) = std::fs::create_dir_all(&target) {
            println!("cargo:warning=Models/{model} could not be created next to the executable: {e}");
            continue;
        }
        for file in FILES {
            let from = source.join(model).join(file);
            let to = target.join(file);
            if is_same_file(&from, &to) {
                continue;
            }
            if let Err(e) = std::fs::copy(&from, &to) {
                println!("cargo:warning=Models/{model}/{file} could not be copied next to the executable: {e}");
            }
        }
    }
}

// The models are large, so a copy that already has the same size and is not older is kept.
fn is_same_file(from: &Path, to: &Path) -> bool {
    let (Ok(a), Ok(b)) = (std::fs::metadata(from), std::fs::metadata(to)) else {
        return false;
    };
    a.len() == b.len() && matches!((a.modified(), b.modified()), (Ok(x), Ok(y)) if y >= x)
}
