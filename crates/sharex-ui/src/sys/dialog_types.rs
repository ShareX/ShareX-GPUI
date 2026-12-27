//! The folders and file types the open and save dialogs hand the system, worked out without the system so they can be
//! tested on any platform: an existing folder to start in ([`super::linux_save`], [`super::macos_dialogs`]), the
//! extensions a macOS panel is limited to ([`super::macos_dialogs`]), and the extension a name typed without one gets
//! where the system doesn't add it ([`super::linux_save`], [`super::macos_dialogs`]).

use crate::open_dialog::OpenOptions;
use crate::save_dialog::{initial_type, FileType};
use std::path::{Path, PathBuf};

/// `directory` when it is an existing folder on disk, so an empty or missing path leaves the starting folder to the
/// system instead of failing or opening nowhere.
#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")), allow(dead_code))]
pub(super) fn existing_directory(directory: &Path) -> Option<&Path> {
    directory.is_dir().then_some(directory)
}

/// `path` with `t`'s extension when it was typed without one, as the Windows dialog's default extension does.
#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")), allow(dead_code))]
pub(super) fn with_default_extension(path: PathBuf, t: Option<&FileType>) -> PathBuf {
    match t.and_then(FileType::default_extension) {
        Some(ext) => crate::save_dialog::with_default_extension(path, ext),
        None => path,
    }
}

/// The name a macOS save panel is given for the suggested `name` (#1524). The panel shows the name with the extension
/// of the type it starts on after it, taking that extension off the name only when it is a declared type's: with a type
/// macOS made up for an extension it doesn't know (`extension_is_dynamic`: the Photo editor's `.sxpe`, the settings
/// backup's `.sxb`) the name showed it twice (`Untitled.sxpe.sxpe`), so the name goes without it and the panel adds it.
/// Only the first of the panel's `extensions` comes off, since the panel adds back only the first type's: a name with
/// another of the type's extensions (`shot.jfif`, where the type starts with `jpg`) or some other made-up one keeps it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn panel_name<'a>(name: &'a str, extensions: &[String], extension_is_dynamic: bool) -> &'a str {
    match name.rfind('.') {
        Some(dot) if extension_is_dynamic && dot > 0 && extensions.first().is_some_and(|e| e.eq_ignore_ascii_case(&name[dot + 1..])) => &name[..dot],
        _ => name,
    }
}

/// The extensions an open panel lets the user pick, which has one list where the Windows dialog has a choice of types:
/// every extension of every type, lower case, each once. `None` (every file) for a folder picker, a picker without
/// types, or one that lists every file (`*`) among its types, as choosing that type in the Windows dialog shows them all.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn open_extensions(options: &OpenOptions) -> Option<Vec<String>> {
    if options.folders || options.file_types.is_empty() || options.file_types.iter().any(|t| t.extensions.iter().any(|e| e == "*")) {
        return None;
    }
    let extensions = unique(options.file_types.iter().flat_map(|t| &t.extensions));
    (!extensions.is_empty()).then_some(extensions)
}

/// The extensions a save panel offers, the type the dialog starts on (the suggested name's, else the first) first: the
/// panel gives a name typed without an extension the first one's, as the C# dialog's `DefaultExtension` does. Every-file
/// types add none.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn save_extensions(types: &[FileType], suggested_name: Option<&str>) -> Vec<String> {
    let start = initial_type(types, suggested_name);
    let first = types.get(start).into_iter();
    let rest = types.iter().enumerate().filter(|(i, _)| *i != start).map(|(_, t)| t);
    unique(first.chain(rest).flat_map(|t| &t.extensions).filter(|e| *e != "*"))
}

/// macOS 15's save panel sometimes doubles the extension (`a.sql` comes back as `a.sql.s`,
/// `ShareX-22.4.0-backup.sxb` as `ShareX-22.4.0-backup.sxb.sxb`): the name without the extra one, as GPUI's own save
/// prompt takes it off. The last part goes when the part before it starts with it, whatever the case, and that part
/// is one of the dialog's `extensions`, so `notes.2.2` or `a.b.b` stay as they are. A dialog without extensions keeps
/// GPUI's rule for a name with two dots (`a.txtx.txt` comes back as `a.txtx`). Only asked on macOS 15 and later.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn without_doubled_extension(mut path: PathBuf, extensions: &[String]) -> PathBuf {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return path };
    let parts: Vec<&str> = name.split('.').collect();
    let doubled = match parts[..] {
        [.., before, last] if parts.len() >= 3 && !last.is_empty() => {
            if extensions.is_empty() {
                parts.len() == 3 && before.starts_with(last)
            } else {
                before.to_ascii_lowercase().starts_with(&last.to_ascii_lowercase())
                    && extensions.iter().any(|e| e.eq_ignore_ascii_case(before))
            }
        }
        _ => false,
    };
    if doubled {
        path.set_extension("");
    }
    path
}

/// Each extension once, lower case, in the order first seen.
fn unique<'a>(extensions: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in extensions.map(|e| e.trim_start_matches('.').to_lowercase()).filter(|e| !e.is_empty()) {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up type's extension is left to the panel, which shows it after the name (#1524); a declared type's stays.
    #[test]
    fn the_panel_adds_a_made_up_types_extension_itself() {
        let sxpe = vec!["sxpe".to_owned()];
        let sxb = vec!["sxb".to_owned()];
        assert_eq!(panel_name("Untitled.sxpe", &sxpe, true), "Untitled");
        assert_eq!(panel_name("Untitled.SXPE", &sxpe, true), "Untitled");
        assert_eq!(panel_name("ShareX-22.4.0-backup.sxb", &sxb, true), "ShareX-22.4.0-backup");
        assert_eq!(panel_name("Untitled.png", &["png".to_owned()], false), "Untitled.png");
        assert_eq!(panel_name(".sxpe", &sxpe, true), ".sxpe");
        assert_eq!(panel_name("Untitled", &sxpe, true), "Untitled");
        // A made-up extension the panel doesn't offer stays: the panel wouldn't add it back.
        assert_eq!(panel_name("Untitled.xyz", &sxpe, true), "Untitled.xyz");
        assert_eq!(panel_name("Untitled.sxpe", &[], true), "Untitled.sxpe");
        // Only the first extension: the panel would show `shot.jpg` for a `shot.jfif` stripped of its own.
        let jpeg = ["jpg", "jpeg", "jpe", "jfif"].map(String::from);
        assert_eq!(panel_name("shot.jfif", &jpeg, true), "shot.jfif");
        assert_eq!(panel_name("shot.jpg", &jpeg, true), "shot");
    }

    #[test]
    fn only_an_existing_folder_is_handed_to_the_dialog() {
        let temp = std::env::temp_dir();
        assert_eq!(existing_directory(&temp), Some(temp.as_path()));
        assert_eq!(existing_directory(Path::new("")), None);
        assert_eq!(existing_directory(&temp.join("sharex-missing-dialog-folder-test")), None);
        let with_dir = OpenOptions::file().start_folder(&temp);
        assert_eq!(with_dir.existing_start_folder(), Some(temp.as_path()));
        let missing = OpenOptions::file().start_folder(temp.join("sharex-missing-dialog-folder-test"));
        assert_eq!(missing.existing_start_folder(), None);
    }

    #[test]
    fn a_name_without_an_extension_gets_the_types() {
        let png = FileType::new("PNG", &["png"]);
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot"), Some(&png)), PathBuf::from("/tmp/shot.png"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot.webp"), Some(&png)), PathBuf::from("/tmp/shot.webp"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot"), Some(&FileType::all("All"))), PathBuf::from("/tmp/shot"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot"), None), PathBuf::from("/tmp/shot"));
        // A date or a version is no extension.
        assert_eq!(with_default_extension(PathBuf::from("/tmp/Screen 03.12.2026"), Some(&png)), PathBuf::from("/tmp/Screen 03.12.2026.png"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/03.12.2026 at noon"), Some(&png)), PathBuf::from("/tmp/03.12.2026 at noon.png"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot."), Some(&png)), PathBuf::from("/tmp/shot.png"));
    }

    /// D160: a JPEG saved from the macOS panel keeps the `.jpeg` the panel gives it (UTType's preferred extension); only a
    /// name with no extension at all gets the type's own first one, `.jpg`.
    #[test]
    fn a_jpeg_chosen_in_the_panel_keeps_its_extension() {
        let jpeg = FileType::new("JPEG", &["jpg", "jpeg", "jpe", "jfif"]);
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot.jpeg"), Some(&jpeg)), PathBuf::from("/tmp/shot.jpeg"));
        assert_eq!(with_default_extension(PathBuf::from("/tmp/shot"), Some(&jpeg)), PathBuf::from("/tmp/shot.jpg"));
    }

    #[test]
    fn an_open_panel_is_limited_to_its_types_unless_one_lists_every_file() {
        let images = OpenOptions::file().file_types(vec![FileType::new("Images", &[".png", "JPG"]), FileType::new("JPEG", &["jpg", "jpeg"])]);
        assert_eq!(open_extensions(&images), Some(vec!["png".to_owned(), "jpg".to_owned(), "jpeg".to_owned()]));
        let with_all = OpenOptions::file().file_types(vec![FileType::new("Images", &["png"]), FileType::all("All")]);
        assert_eq!(open_extensions(&with_all), None);
        assert_eq!(open_extensions(&OpenOptions::file()), None);
        assert_eq!(open_extensions(&OpenOptions::folder().file_types(vec![FileType::new("PNG", &["png"])])), None);
    }

    #[test]
    fn a_save_panel_offers_the_starting_types_extension_first() {
        let types = [FileType::new("PNG", &["png"]), FileType::new("JPEG", &["jpg", "jpeg"]), FileType::all("All files")];
        assert_eq!(save_extensions(&types, Some("shot.png")), ["png", "jpg", "jpeg"]);
        assert_eq!(save_extensions(&types, Some("shot.JPEG")), ["jpg", "jpeg", "png"]);
        assert_eq!(save_extensions(&types, None), ["png", "jpg", "jpeg"]);
        assert!(save_extensions(&[FileType::all("All")], Some("a.png")).is_empty());
    }

    #[test]
    fn a_doubled_extension_is_taken_off() {
        let none: [String; 0] = [];
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/a.sql.s"), &none), PathBuf::from("/tmp/a.sql"));
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/a.txtx.txt"), &none), PathBuf::from("/tmp/a.txtx"));
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/shot.png"), &none), PathBuf::from("/tmp/shot.png"));
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/shot.tar.gz"), &none), PathBuf::from("/tmp/shot.tar.gz"));
    }

    /// One rule for any number of dots: the part before the last is one of the dialog's extensions and starts with
    /// the last, whatever the case.
    #[test]
    fn a_doubled_extension_goes_only_after_one_of_the_dialogs_extensions() {
        let sql = vec!["sql".to_string()];
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/a.sql.s"), &sql), PathBuf::from("/tmp/a.sql"));
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/my.report.sql.s"), &sql), PathBuf::from("/tmp/my.report.sql"));
        assert_eq!(without_doubled_extension(PathBuf::from("/tmp/A.SQL.s"), &sql), PathBuf::from("/tmp/A.SQL"));
        let png = vec!["png".to_string()];
        for kept in ["/tmp/notes.2.2", "/tmp/a.b.b", "/tmp/shot.png", "/tmp/a.png."] {
            assert_eq!(without_doubled_extension(PathBuf::from(kept), &png), PathBuf::from(kept), "{kept}");
        }
    }

    #[test]
    fn a_doubled_extension_after_a_dotted_name_is_taken_off_when_it_is_the_dialogs() {
        let sxb = ["sxb".to_string()];
        let backup = PathBuf::from("/tmp/ShareX-22.4.0-backup.sxb.sxb");
        assert_eq!(without_doubled_extension(backup.clone(), &sxb), PathBuf::from("/tmp/ShareX-22.4.0-backup.sxb"));
        assert_eq!(without_doubled_extension(backup.clone(), &[]), backup);
        let version = PathBuf::from("/tmp/notes.v1.2.2");
        assert_eq!(without_doubled_extension(version.clone(), &sxb), version);
        let once = PathBuf::from("/tmp/ShareX-22.4.0-backup.sxb");
        assert_eq!(without_doubled_extension(once.clone(), &sxb), once);
    }
}
