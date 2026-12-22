//! Image effect packages (`ImageEffectPackager`): a `.sxie` file is a zip of the preset (`Config.json`) and the images
//! its effects draw, kept in a folder under the image effects folder (`%ShareXImageEffects%`).

use sharex_core::image_effects::ImageEffectPreset;
use std::io::{Read, Write};
use std::path::{Component, Path};

/// `ImageEffectPackager.ConfigFileName`.
pub const CONFIG_FILE_NAME: &str = "Config.json";

/// `ZipManager.Extract`'s limit for a package (`maxUncompressedSize: 100_000_000`).
pub const MAX_UNCOMPRESSED: u64 = 100_000_000;

/// The preset as a package holds it (`JsonHelpers.SerializeToString(preset, binder: ImageEffectsSerializationBinder)`):
/// indented, each effect's `$type` only its class name (`KnownTypesSerializationBinder.BindToName`).
pub fn package_json(preset: &ImageEffectPreset) -> String {
    let mut preset = preset.clone();
    for effect in &mut preset.effects {
        let short = effect.type_name().to_string();
        effect.set_raw("$type", serde_json::Value::String(short));
    }
    serde_json::to_string_pretty(&preset).unwrap_or_default()
}

/// `ImageEffectPackager.Package`: `Config.json` and every image file under `assets` (named from the assets folder's
/// own name down, so they extract into a folder of that name).
pub fn package(output: &Path, json: &str, assets: Option<&Path>) -> std::io::Result<()> {
    let file = std::fs::File::create(output)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file(CONFIG_FILE_NAME, options).map_err(std::io::Error::other)?;
    zip.write_all(json.as_bytes())?;
    if let Some(assets) = assets.filter(|a| a.is_dir()) {
        let parent = assets.parent().unwrap_or(assets);
        let mut files = Vec::new();
        collect_files(assets, &mut files);
        for path in files.into_iter().filter(|p| sharex_core::files::is_image_file(p)) {
            let Ok(relative) = path.strip_prefix(parent) else { continue };
            let name = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            zip.start_file(name, options).map_err(std::io::Error::other)?;
            zip.write_all(&std::fs::read(&path)?)?;
        }
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

fn collect_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect_files(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// `ImageEffectPackager.ExtractPackage`: the package's images into `destination` (keeping their folders, never
/// outside it) and its `Config.json`, or `None` without one. A package over 100 MB unpacked is refused.
pub fn extract(package: &Path, destination: &Path) -> std::io::Result<Option<String>> {
    extract_within(package, destination, MAX_UNCOMPRESSED)
}

fn extract_within(package: &Path, destination: &Path, limit: u64) -> std::io::Result<Option<String>> {
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(package)?)).map_err(std::io::Error::other)?;
    let total: u64 = (0..archive.len()).filter_map(|i| archive.by_index_raw(i).ok().map(|e| e.size())).sum();
    if total > limit {
        return Err(std::io::Error::other(format!("the package is {total} bytes unpacked, more than {limit}")));
    }
    std::fs::create_dir_all(destination)?;
    // The declared sizes can lie: the bytes really written count against the same limit.
    let mut budget = limit;
    let mut config = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(std::io::Error::other)?;
        let name = entry.name().map_err(std::io::Error::other)?.replace('\\', "/");
        let file_name = name.rsplit('/').next().unwrap_or("").to_string();
        if sharex_core::files::is_image_file(Path::new(&file_name)) {
            // Only plain relative names: no root, no drive, no `..` (`fullPath.StartsWith(destination)`).
            let relative = Path::new(&name);
            if file_name.is_empty() || !relative.components().all(|c| matches!(c, Component::Normal(_))) {
                continue;
            }
            let target = destination.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(&target)?;
            let written = std::io::copy(&mut entry.by_ref().take(budget + 1), &mut out)?;
            if written > budget {
                drop(out);
                let _ = std::fs::remove_file(&target);
                return Err(std::io::Error::other(format!("the package unpacks to more than {limit} bytes")));
            }
            budget -= written;
        } else if config.is_none() && name.eq_ignore_ascii_case(CONFIG_FILE_NAME) {
            let mut text = String::new();
            let read = entry.by_ref().take(budget + 1).read_to_string(&mut text)? as u64;
            if read > budget {
                return Err(std::io::Error::other(format!("the package unpacks to more than {limit} bytes")));
            }
            budget -= read;
            config = Some(sharex_core::settings::strip_bom(&text).to_string());
        }
    }
    Ok(config)
}

/// `ImageEffectsViewModel.SanitizeImportedPreset`: an imported preset's image paths are kept only when they are in
/// the image effects folder, so a package can't point an effect at any file on the computer.
pub fn sanitize_imported(preset: &mut ImageEffectPreset, effects_folder: &Path) {
    let folder = effects_folder.to_string_lossy();
    for effect in &mut preset.effects {
        let prop = match effect.type_name() {
            "DrawImage" => "ImageLocation",
            "DrawBackgroundImage" => "ImageFilePath",
            "DrawParticles" => "ImageFolder",
            _ => continue,
        };
        let path = effect.text(prop);
        if !path.is_empty() && !crate::drawings::is_path_in_folder(&path, &folder) {
            effect.set_text(prop, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::image_effects::{effect_def, PresetEffect};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        sharex_test_support::temp_dir(format!("sxie-{name}"))
    }

    #[test]
    fn package_json_names_types_by_class_only() {
        let preset = sharex_core::image_effects::default_presets().remove(0);
        let json = package_json(&preset);
        assert!(json.contains(r#""$type": "Canvas""#), "{json}");
        // It reads back with the short names.
        let back: ImageEffectPreset = serde_json::from_str(&json).unwrap();
        assert_eq!(back.effects[0].type_name(), "Canvas");
    }

    #[test]
    fn a_package_round_trips_its_preset_and_images() {
        let dir = temp_dir("roundtrip");
        let effects = dir.join("effects");
        let assets = effects.join("Frame");
        std::fs::create_dir_all(assets.join("sub")).unwrap();
        std::fs::write(assets.join("logo.png"), b"png").unwrap();
        std::fs::write(assets.join("sub").join("bg.jpg"), b"jpg").unwrap();
        std::fs::write(assets.join("notes.txt"), b"not an image").unwrap();
        let file = dir.join("Frame.sxie");
        package(&file, "{\"Name\":\"Frame\"}", Some(&assets)).unwrap();

        let out = dir.join("out");
        let json = extract(&file, &out).unwrap();
        assert_eq!(json.as_deref(), Some("{\"Name\":\"Frame\"}"));
        assert_eq!(std::fs::read(out.join("Frame").join("logo.png")).unwrap(), b"png");
        assert_eq!(std::fs::read(out.join("Frame").join("sub").join("bg.jpg")).unwrap(), b"jpg");
        assert!(!out.join("Frame").join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracting_never_writes_outside_the_destination() {
        let dir = temp_dir("slip");
        let file = dir.join("evil.sxie");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("../escape.png", options).unwrap();
            zip.write_all(b"x").unwrap();
            zip.start_file("Config.json", options).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
        }
        let out = dir.join("out");
        assert_eq!(extract(&file, &out).unwrap().as_deref(), Some("{}"));
        assert!(!dir.join("escape.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bytes_written_count_against_one_limit() {
        let dir = temp_dir("budget");
        let file = dir.join("big.sxie");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            for name in ["a.png", "b.png", "c.png"] {
                zip.start_file(name, options).unwrap();
                zip.write_all(&[7u8; 400]).unwrap();
            }
            zip.finish().unwrap();
        }
        // Each entry fits, the three together don't.
        assert!(extract_within(&file, &dir.join("out"), 1000).is_err());
        assert!(extract_within(&file, &dir.join("out2"), 1200).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_image_paths_outside_the_effects_folder_are_cleared() {
        let dir = temp_dir("sanitize");
        // A path through a link is refused (as C# `HasReparsePoint`), and macOS's temp folder is under the `/var` link.
        // Only there: on Windows `canonicalize` gives a `\\?\` path, which is refused as a device path.
        let dir = if cfg!(target_os = "macos") { dir.canonicalize().unwrap() } else { dir };
        let effects = dir.join("ImageEffects");
        std::fs::create_dir_all(effects.join("Frame")).unwrap();
        let mut preset = ImageEffectPreset::default();
        let mut inside = PresetEffect::new(effect_def("DrawImage").unwrap());
        inside.set_text("ImageLocation", &effects.join("Frame").join("logo.png").to_string_lossy());
        let mut outside = PresetEffect::new(effect_def("DrawBackgroundImage").unwrap());
        outside.set_text("ImageFilePath", &dir.join("secret.png").to_string_lossy());
        preset.effects = vec![inside, outside];
        sanitize_imported(&mut preset, &effects);
        assert!(!preset.effects[0].text("ImageLocation").is_empty());
        assert_eq!(preset.effects[1].text("ImageFilePath"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
