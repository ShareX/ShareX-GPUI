//! Reads a rendered page with the real PP-OCRv6 models from this crate's `models/` folder.

use std::path::Path;

use sharex_ocr::{DEFAULT_MIN_SCORE, OcrEngine};

fn models_folder() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("models")
}

#[test]
fn reads_lines_and_paragraphs() {
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/paragraphs.png")).unwrap().to_rgba8();
    let mut engine = OcrEngine::new(&models_folder()).unwrap();
    assert!(engine.detection_model_folder().ends_with("PP-OCRv6_small_det"));
    let result = engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap();
    let text = result.text(false, true, "\n");
    assert_eq!(
        text,
        "ShareX OCR test\n\nThe quick brown fox jumps over the lazy dog.\nScreenshots are read offline with PaddleOCR.\n\nA second paragraph starts after a wider gap.\nNumbers 12345 and symbols: 50% & more!"
    );
    for region in &result.regions {
        assert!(region.score >= DEFAULT_MIN_SCORE);
        assert!(region.bounds.left >= 0.0 && region.bounds.right <= image.width() as f32);
    }
}

#[test]
fn engines_load_again_after_a_failed_load() {
    // ONNX Runtime allows one environment per process; a failed engine and later ones share it.
    assert!(OcrEngine::new(&std::env::temp_dir().join("sharex-ocr-no-models-here")).is_err());
    drop(OcrEngine::new(&models_folder()).unwrap());
    assert!(OcrEngine::new(&models_folder()).is_ok());
}

#[test]
fn a_blank_image_has_no_text() {
    let image = image::RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
    let mut engine = OcrEngine::new(&models_folder()).unwrap();
    let result = engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap();
    assert!(result.regions.is_empty() && result.lines.is_empty());
    assert!(engine.recognize(&image::RgbaImage::new(0, 0), DEFAULT_MIN_SCORE).unwrap().regions.is_empty());
}
