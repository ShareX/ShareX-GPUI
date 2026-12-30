//! The desktop wallpaper on macOS (`MacOSDesktopWallpaperService`): the main screen's picture from AppKit, and its
//! placement from the current Space's settings in the `com.apple.desktop` defaults (`defaults read`), Fill when they
//! cannot be read. ShareX asks System Events for the picture (`osascript`), for which macOS asks the user whether ShareX
//! may control that app.
//!
//! Apple's own pictures are HEIC, which the editor cannot decode: `sips`, a part of macOS, converts those to PNG once.
//!
//! The parsers take text and are tested on every system; only the commands need macOS.

// Everything but the tests' fixtures is reached from `lookup`, which only macOS builds call.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::{DesktopWallpaper, WallpaperLayout};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How long a command may take (`WaitForExit(2000)`).
const COMMAND_TIMEOUT: Duration = Duration::from_millis(2000);

/// How long the conversion of a picture may take. Apple's have 36 million pixels.
const CONVERSION_TIMEOUT: Duration = Duration::from_secs(30);

/// The main screen's picture when it was last asked for ([`note_picture`]).
static PICTURE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Asks AppKit for the main screen's picture, for the next [`lookup`], which may run on another thread. Only the main
/// thread may ask; on another one the last answer stays.
#[cfg(target_os = "macos")]
pub(crate) fn note_picture() {
    use objc2_app_kit::{NSScreen, NSWorkspace};
    let Some(main_thread) = objc2::MainThreadMarker::new() else { return };
    let url = NSScreen::mainScreen(main_thread).and_then(|screen| NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen));
    let path = url.and_then(|url| url.path()).map(|path| PathBuf::from(path.to_string()));
    *PICTURE.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

/// The desktop wallpaper (`TryGetDesktopWallpaper`).
pub(crate) fn lookup() -> Option<DesktopWallpaper> {
    let picture = PICTURE.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|p| p.is_file())?;
    let path = if can_decode(&picture) { picture } else { crate::sys::wallpaper_convert::convert_in(&converted_folder()?, &picture, write_png)? };
    Some(DesktopWallpaper { path, layout: layout().unwrap_or(WallpaperLayout::Fill) })
}

/// Whether the editor can open the picture as it is.
fn can_decode(picture: &Path) -> bool {
    image::ImageFormat::from_path(picture).is_ok_and(|format| format.reading_enabled())
}

/// The folder of the converted wallpapers, in the user's own caches.
fn converted_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(home.join("Library/Caches/com.getsharex.ShareX/wallpapers"))
}

/// Writes the picture `source` to `temp` and moves it to `output`, so there is never half a PNG there.
fn write_png(source: &Path, temp: &Path, output: &Path) -> anyhow::Result<()> {
    let args = ["-s".as_ref(), "format".as_ref(), "png".as_ref(), source.as_os_str(), "--out".as_ref(), temp.as_os_str()];
    let converted = crate::sys::process::run("/usr/bin/sips", &args, CONVERSION_TIMEOUT).is_some_and(|r| r.success);
    let done = if converted && temp.is_file() { std::fs::rename(temp, output).map_err(Into::into) } else { Err(anyhow::anyhow!("sips made no PNG")) };
    if done.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    done
}

/// The current Space's wallpaper layout (`TryGetDesktopWallpaperLayout`).
fn layout() -> Option<WallpaperLayout> {
    let uuid = current_space_uuid(&run("defaults", &["read", "com.apple.spaces"])?).filter(|u| !u.trim().is_empty())?;
    let block = desktop_settings_block(&run("defaults", &["read", "com.apple.desktop", "Background"])?, &uuid)?;
    Some(map_layout(assigned_value(&block, "Placement").as_deref(), assigned_value(&block, "ImageScaling").as_deref()))
}

/// A command's output when it exits with 0 and prints something (`TryRunProcess`).
fn run(program: &str, args: &[&str]) -> Option<String> {
    crate::sys::process::run(program, args, COMMAND_TIMEOUT).filter(|r| r.success && !r.stdout.trim().is_empty()).map(|r| r.stdout)
}

/// The layout from the settings' `Placement`, else their `ImageScaling` (`MapDesktopWallpaperLayout`).
pub(crate) fn map_layout(placement: Option<&str>, scaling: Option<&str>) -> WallpaperLayout {
    match placement.map(str::trim) {
        Some("Center") => return WallpaperLayout::Center,
        Some("Tile") => return WallpaperLayout::Tile,
        Some("StretchToFillScreen") => return WallpaperLayout::Stretch,
        Some("FitToScreen") => return WallpaperLayout::Fit,
        Some("FillScreen") => return WallpaperLayout::Fill,
        _ => {}
    }
    match scaling.map(str::trim) {
        Some("none") => WallpaperLayout::Center,
        Some("proportionally" | "proportionallyDown") => WallpaperLayout::Fit,
        Some("axesIndependently") => WallpaperLayout::Stretch,
        _ => WallpaperLayout::Fill,
    }
}

/// The current Space's UUID in `defaults read com.apple.spaces` (`TryGetCurrentSpaceUuid`): the first `uuid = "..."`
/// after a `Current Space` line. It can be empty (the main display's first Space).
pub(crate) fn current_space_uuid(spaces: &str) -> Option<String> {
    let mut in_current = false;
    for raw in spaces.split('\n') {
        let line = raw.trim();
        if line.starts_with("\"Current Space\"") || line.starts_with("Current Space") {
            in_current = true;
            continue;
        }
        if in_current
            && line.starts_with("uuid =")
            && let (Some(first), Some(last)) = (line.find('"'), line.rfind('"'))
            && last > first
        {
            return Some(line[first + 1..last].to_string());
        }
    }
    None
}

/// The `default = { ... }` block inside the `"<uuid>" = { ... }` entry of `defaults read com.apple.desktop
/// Background` (`TryExtractDesktopSettingsBlock`), its lines trimmed and ended with a newline.
///
/// ShareX looks for the text `"<uuid>"` and `default = {` at the start of a line, but `defaults` pads the space before
/// a dictionary's brace (`default =     {`) and leaves a UUID key unquoted when it can, so ShareX finds no block in
/// that output and falls back to Fill. Here any spacing and an unquoted key are accepted too.
pub(crate) fn desktop_settings_block(desktop: &str, uuid: &str) -> Option<String> {
    let count = |s: &str, c: char| s.chars().filter(|&x| x == c).count() as i32;
    let quoted = format!("\"{uuid}\"");
    let opens_entry = |line: &str| line.starts_with(&quoted) || line.strip_prefix(uuid).is_some_and(|rest| rest.starts_with([' ', '\t', '=']));
    let opens_default =
        |line: &str| line.strip_prefix("default").map(str::trim_start).and_then(|rest| rest.strip_prefix('=')).is_some_and(|rest| rest.trim_start().starts_with('{'));
    let mut block = String::new();
    let (mut in_uuid, mut in_default) = (false, false);
    let (mut depth, mut default_depth) = (0i32, 0i32);
    for raw in desktop.split('\n') {
        let line = raw.trim();
        if !in_uuid {
            if opens_entry(line) {
                in_uuid = true;
                depth += count(line, '{') - count(line, '}');
            }
            continue;
        }
        if !in_default && opens_default(line) {
            in_default = true;
            default_depth = depth + count(line, '{') - count(line, '}');
            block.push_str(line);
            block.push('\n');
            depth = default_depth;
            continue;
        }
        depth += count(line, '{') - count(line, '}');
        if in_default {
            block.push_str(line);
            block.push('\n');
            if depth < default_depth {
                return Some(block);
            }
        }
        if depth <= 0 {
            break;
        }
    }
    None
}

/// The value of the first `key = value;` line in `block`, without the semicolon and quotes (`TryReadAssignedValue`).
pub(crate) fn assigned_value(block: &str, key: &str) -> Option<String> {
    let prefix = format!("{key} = ");
    block.split('\n').map(str::trim).find_map(|line| line.strip_prefix(&prefix)).map(|v| v.trim().trim_end_matches(';').trim().trim_matches('"').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_the_editor_cannot_open_are_converted() {
        for picture in ["/a/Beach.jpg", "/a/b.PNG", "/a/c.tiff"] {
            assert!(can_decode(Path::new(picture)), "{picture}");
        }
        for picture in ["/System/Library/CoreServices/DefaultDesktop.heic", "/a/b.avif", "/a/none"] {
            assert!(!can_decode(Path::new(picture)), "{picture}");
        }
    }

    /// `sips` goes by what a file holds, so a PNG by another name stands in for a HEIC here.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_picture_is_converted_once() {
        let dir = sharex_test_support::temp_dir("wallpaper-heic");
        let source = dir.join("Dü ne.heic");
        image::RgbImage::new(4, 3).save_with_format(&source, image::ImageFormat::Png).unwrap();
        let cache = dir.join("cache");
        let png = crate::sys::wallpaper_convert::convert_in(&cache, &source, write_png).unwrap();
        assert_eq!(image::image_dimensions(&png).unwrap(), (4, 3));
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
        std::fs::write(&source, b"not a picture").unwrap();
        assert_eq!(crate::sys::wallpaper_convert::convert_in(&cache, &source, write_png), None);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
    }

    const SPACES: &str = r#"{
    SpacesDisplayConfiguration =     {
        "Management Data" =         {
            Monitors =             (
                                {
                    "Current Space" =                     {
                        Collapsed = 0;
                        ManagedSpaceID = 4;
                        id64 = 4;
                        type = 0;
                        uuid = "8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55";
                        wsid = 4;
                    };
                    "Display Identifier" = Main;
                    Spaces =                     (
                                                {
                            uuid = "";
                        }
                    );
                }
            );
        };
    };
}"#;

    const DESKTOP: &str = r#"{
    "1D0C8F0A-0000-0000-0000-000000000000" =     {
        default =         {
            ImageFilePath = "/System/Library/Desktop Pictures/Other.heic";
            Placement = Tile;
        };
    };
    "8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55" =     {
        37D8832A-2D66-02CA-B9F7-8F30A301B230 =         {
            ImageFilePath = "/Users/u/Pictures/display2.png";
            Placement = Center;
        };
        default =         {
            BackgroundColor =             (
                "0.2",
                "0.2",
                "0.2"
            );
            ImageFilePath = "/Users/u/Pictures/wall.jpg";
            NewImageFilePath = "/Users/u/Pictures/wall.jpg";
            NoImage = 0;
            Placement = FitToScreen;
            ImageScaling = proportionallyUpOrDown;
        };
    };
    spaces =     {
    };
}"#;

    #[test]
    fn the_current_space_uuid_is_the_first_after_current_space() {
        assert_eq!(current_space_uuid(SPACES).as_deref(), Some("8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55"));
        assert_eq!(current_space_uuid("\"Current Space\" = {\nuuid = \"\";\n}").as_deref(), Some(""));
        assert_eq!(current_space_uuid("uuid = \"ABC\";"), None);
    }

    #[test]
    fn the_default_block_of_the_space_holds_its_placement() {
        // Indented as `defaults` prints it, with `default` after another display's block.
        let block = desktop_settings_block(DESKTOP, "8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55").unwrap();
        assert!(block.starts_with("default =         {\n"), "{block}");
        assert_eq!(assigned_value(&block, "Placement").as_deref(), Some("FitToScreen"));
        assert_eq!(assigned_value(&block, "ImageFilePath").as_deref(), Some("/Users/u/Pictures/wall.jpg"));
        assert_eq!(assigned_value(&block, "ImageScaling").as_deref(), Some("proportionallyUpOrDown"));
        assert!(!block.contains("display2"));
        // ShareX's own spelling, without the padding, and an unquoted key are found too.
        assert!(desktop_settings_block("{\n\"X\" = {\ndefault = {\nPlacement = Tile;\n};\n};\n}", "X").is_some_and(|b| b.contains("Placement = Tile;")));
        let unquoted = DESKTOP.replace("\"8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55\"", "8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55");
        assert_eq!(desktop_settings_block(&unquoted, "8B1E7D52-4A1C-4F1E-9C1B-2D7F3E1A6C55"), Some(block));
        // A key that only starts with the UUID is another entry.
        assert_eq!(desktop_settings_block("{\nX2 = {\ndefault = {\nPlacement = Tile;\n};\n};\n}", "X"), None);
        assert_eq!(desktop_settings_block(DESKTOP, "missing"), None);
        // A space without a default block.
        assert_eq!(desktop_settings_block("{\n\"X\" = {\nother = {\nPlacement = Tile;\n};\n};\n\"Y\" = {\ndefault = {\n};\n};\n}", "X"), None);
    }

    #[test]
    fn the_placement_wins_over_the_scaling() {
        use WallpaperLayout::*;
        assert_eq!(map_layout(Some("Center"), Some("proportionally")), Center);
        assert_eq!(map_layout(Some("Tile"), None), Tile);
        assert_eq!(map_layout(Some("StretchToFillScreen"), None), Stretch);
        assert_eq!(map_layout(Some("FitToScreen"), None), Fit);
        assert_eq!(map_layout(Some("FillScreen"), Some("none")), Fill);
        assert_eq!(map_layout(Some("Other"), Some("none")), Center);
        assert_eq!(map_layout(None, Some("proportionallyDown")), Fit);
        assert_eq!(map_layout(None, Some("axesIndependently")), Stretch);
        assert_eq!(map_layout(None, Some("proportionallyUpOrDown")), Fill);
        assert_eq!(map_layout(None, None), Fill);
    }
}
