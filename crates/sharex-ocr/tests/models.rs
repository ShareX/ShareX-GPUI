//! Reads a rendered page with the real models from this crate's `models/` folder.

use std::path::Path;

mod support;

use sharex_ocr::{DEFAULT_MIN_SCORE, DOWNLOADABLE_MODELS, OcrEngine};
use support::{engine_with_script_models, script_models_folder};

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

#[test]
fn reads_cyrillic_and_korean_beside_english() {
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scripts.png")).unwrap().to_rgba8();
    let result = engine_with_script_models().recognize(&image, DEFAULT_MIN_SCORE).unwrap();
    assert_eq!(
        result.text(false, false, "\n"),
        "Обновление Glamsterdam для Ethereum выйдет в 2026 году.\nБългарският език използва кирилица. Ъгъл, въздух, щъркел.\n\
         Click Настройки to open the settings.\nShareX 설정에서 OCR 언어를 선택하세요.\nThis line is plain English with 42 items."
    );
}

fn read_short_scripts(engine: &mut OcrEngine) -> String {
    read_fixture(engine, "short-scripts.png")
}

fn read_fixture(engine: &mut OcrEngine, name: &str) -> String {
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap().to_rgba8();
    engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap().text(false, false, "\n")
}

#[test]
fn reads_short_words_of_several_scripts_in_a_line() {
    assert_eq!(
        read_short_scripts(&mut engine_with_script_models()),
        "Status: Готово\nДа / Нет\n한\nПривет 안녕하세요!\nReady: 완료\nC:\\Users\\Иван\\Documents\nSettings (Настройки) 25%"
    );
}

#[test]
fn latin_codes_beside_cyrillic_stay_latin() {
    let text = read_fixture(&mut engine_with_script_models(), "codes.png");
    assert_eq!(text, "Status: Готово; ABC-123\nAB123 / готово");
}

/// The Cyrillic model writes letters of Latin words as Cyrillic ones ("SһагеХ" for "ShareX").
#[test]
fn latin_words_in_russian_text_come_out_in_latin_letters() {
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/latin-words.png")).unwrap().to_rgba8();
    let mut engine = engine_with_script_models();
    let [cyrillic, _] = DOWNLOADABLE_MODELS;
    for chosen in [None, Some(cyrillic)] {
        assert_eq!(
            engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, chosen).unwrap().text(false, false, "\n"),
            "Мы используем ShareX каждый день.\nСеть Ethereum ждёт обновление.\nОбновление Glamsterdam выйдет скоро."
        );
    }
}

/// A chosen language has its model read every line, which must not spell what is not in its script differently.
#[test]
fn a_chosen_language_leaves_the_rest_of_the_text_as_it_is() {
    let mut engine = engine_with_script_models();
    for name in ["paragraphs.png", "codes.png", "scripts.png", "short-scripts.png"] {
        let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap().to_rgba8();
        let auto = engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap().text(false, false, "\n");
        for model in DOWNLOADABLE_MODELS {
            let chosen = engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(model)).unwrap().text(false, false, "\n");
            assert_eq!(chosen, auto, "{name} read as {}", model.name);
        }
    }
}

#[test]
fn a_damaged_script_model_does_not_stop_the_others() {
    let root = sharex_test_support::temp_path("ocr-damaged-model");
    for (from, name) in [
        (models_folder(), "PP-OCRv6_small_det"),
        (models_folder(), "PP-OCRv6_small_rec"),
        (script_models_folder(), "cyrillic_PP-OCRv5_mobile_rec"),
        (script_models_folder(), "korean_PP-OCRv5_mobile_rec"),
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        for file in ["inference.onnx", "inference.yml"] {
            std::fs::copy(from.join(name).join(file), root.join(name).join(file)).unwrap();
        }
    }
    std::fs::write(root.join("cyrillic_PP-OCRv5_mobile_rec/inference.onnx"), b"damaged").unwrap();
    let mut engine = OcrEngine::new(&root).unwrap();
    for _ in 0..2 {
        let text = read_short_scripts(&mut engine);
        assert!(text.contains("Status:") && text.contains("한\n") && text.contains("Ready: 완료"), "{text}");
    }
    // Asked for by name, the damaged one is an error, also after it has failed before.
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/short-scripts.png")).unwrap().to_rgba8();
    let [cyrillic, korean] = DOWNLOADABLE_MODELS;
    for _ in 0..2 {
        let error = engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).unwrap_err();
        assert!(error.to_string().contains("cyrillic_PP-OCRv5_mobile_rec"), "{error:#}");
        assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(korean)).is_ok());
    }
    // Replaced files are read again, without a restart.
    let replaced = "cyrillic_PP-OCRv5_mobile_rec/inference.onnx";
    std::fs::copy(script_models_folder().join(replaced), root.join(replaced)).unwrap();
    assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).is_ok());

    // One that loads and then can't read (the detection model in its place) is not kept in memory either.
    std::fs::copy(root.join("PP-OCRv6_small_det/inference.onnx"), root.join(replaced)).unwrap();
    let mut engine = OcrEngine::new(&root).unwrap();
    assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).is_err());
    std::fs::copy(script_models_folder().join(replaced), root.join(replaced)).unwrap();
    assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).is_ok());

    // A good copy in the downloads folder takes the place of a damaged one next to the application.
    std::fs::write(root.join(replaced), b"damaged").unwrap();
    let mut engine = OcrEngine::new(&root).unwrap();
    assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).is_err());
    engine.add_script_models(&script_models_folder());
    assert!(engine.recognize_trusting(&image, DEFAULT_MIN_SCORE, Some(cyrillic)).is_ok());
}

#[test]
fn without_script_models_the_text_may_be_missed_until_they_are_added() {
    let mut engine = OcrEngine::new(&models_folder()).unwrap();
    let image = image::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/short-scripts.png")).unwrap().to_rgba8();
    let before = engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap();
    assert!(before.may_miss_text);
    assert!(!before.text(false, false, "\n").contains("Готово"));
    // As after a download: the same engine picks them up.
    engine.add_script_models(&script_models_folder());
    let after = engine.recognize(&image, DEFAULT_MIN_SCORE).unwrap();
    assert!(after.text(false, false, "\n").contains("Готово"));
}
