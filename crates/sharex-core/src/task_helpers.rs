//! File naming and folders for task outputs (`TaskHelpers.GetFileName`, `GetScreenshotsFolder`,
//! `HandleExistsFile`).

use crate::enums::FileExistAction;
use crate::name_parser::{NameParser, NameParserType};
use crate::paths::{AppPaths, absolute_path};
use crate::settings::{ApplicationConfig, TaskSettings};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What is known about a capture (`TaskMetadata`).
#[derive(Clone, Debug, Default)]
pub struct TaskMetadata {
    pub image_size: Option<(u32, u32)>,
    pub window_title: Option<String>,
    pub process_name: Option<String>,
}

fn parser_for(kind: NameParserType, metadata: &TaskMetadata) -> NameParser {
    let mut p = NameParser::new(kind);
    if let Some((w, h)) = metadata.image_size {
        p.image_width = w;
        p.image_height = h;
    }
    p.window_text = metadata.window_title.clone().filter(|t| !t.is_empty());
    p.process_name = metadata.process_name.clone().filter(|t| !t.is_empty());
    p
}

/// Whether a window pattern can be used for this capture: the window's title is known (`TaskHelpers.GetFileName`'s own
/// test) and so is every window value the pattern asks for. `NameParser` leaves a token it has no value for as literal
/// text, so a pattern with `%pn` and an unknown process would name a file `%pn_aB3dE5gH7j.png`. C# has that hole
/// too (`ProcessName != null`); here such a capture falls back to the normal pattern instead.
fn window_pattern_usable(pattern: &str, p: &NameParser) -> bool {
    !pattern.is_empty()
        && p.window_text.is_some()
        && (p.process_name.is_some() || !pattern.contains("%pn"))
}

/// The parser `TaskHelpers.GetFileName` builds: the metadata, the name length limits and, when the task uses
/// one, its custom time zone.
fn file_name_parser(
    config: &ApplicationConfig,
    task: &TaskSettings,
    metadata: &TaskMetadata,
) -> NameParser {
    let advanced = task.advanced();
    let upload = task.upload();
    let mut p = parser_for(NameParserType::FileName, metadata);
    p.auto_increment_number = config.name_parser_auto_increment_number;
    p.max_name_length = advanced.name_pattern_max_length.max(0) as usize;
    p.max_title_length = advanced.name_pattern_max_title_length.max(0) as usize;
    // `TaskHelpers.GetFileName`: the custom zone names the file only when the task uses one.
    p.custom_time_zone = upload
        .use_custom_time_zone
        .then(|| upload.custom_time_zone.clone());
    p
}

/// The file name of a task's output, from the name patterns; advances the auto increment number in `config`.
pub fn get_file_name(
    config: &mut ApplicationConfig,
    task: &TaskSettings,
    extension: Option<&str>,
    metadata: &TaskMetadata,
) -> String {
    let upload = task.upload();
    let mut p = file_name_parser(config, task, metadata);
    let pattern = if window_pattern_usable(&upload.name_format_pattern_active_window, &p) {
        &upload.name_format_pattern_active_window
    } else {
        &upload.name_format_pattern
    };
    let mut name = p.parse(pattern);
    config.name_parser_auto_increment_number = p.auto_increment_number;
    if let Some(ext) = extension.filter(|e| !e.is_empty()) {
        name.push('.');
        name.push_str(ext.trim_start_matches('.'));
    }
    name
}

/// The folder a task saves to: the task's own folder, or the screenshots folder with the sub folder pattern.
pub fn get_screenshots_folder(
    paths: &AppPaths,
    config: &ApplicationConfig,
    task: &TaskSettings,
    metadata: &TaskMetadata,
) -> PathBuf {
    let mut p = parser_for(NameParserType::FilePath, metadata);
    if task.override_screenshots_folder && !task.screenshots_folder.is_empty() {
        return absolute_path(&p.parse(&task.screenshots_folder));
    }
    let pattern =
        if window_pattern_usable(&config.save_image_sub_folder_pattern_window, &p) {
            &config.save_image_sub_folder_pattern_window
        } else {
            &config.save_image_sub_folder_pattern
        };
    let sub = p.parse(pattern);
    let folder = paths.screenshots_parent_folder(config).join(sub);
    absolute_path(&folder.to_string_lossy())
}

/// `FileHelpers.GetUniqueFilePath`: `name (2).png`, `name (3).png`, ...
pub fn unique_file_path(path: &Path) -> PathBuf {
    unique_path(path, |p| p.exists())
}

fn unique_path(path: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    if !taken(path) {
        return path.to_path_buf();
    }
    let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // `^(.+) \((\d+)\)$`: only a plain count after a name continues (`name (-3)` or `name (+3)` is a name of its own),
    // and a count too large to go on from starts again rather than overflow.
    let mut number: u64 = 1;
    if let Some(open) = stem.rfind(" (")
        && open > 0
        && stem.ends_with(')')
    {
        let digits = &stem[open + 2..stem.len() - 1];
        if !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = digits.parse::<u64>()
            && n < u64::MAX
        {
            number = n;
            stem.truncate(open);
        }
    }
    loop {
        number += 1;
        let candidate = folder.join(format!("{stem} ({number}){ext}"));
        if !taken(&candidate) {
            return candidate;
        }
    }
}

/// What to do with an output path that exists already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExistingFile {
    Use(PathBuf),
    /// `FileExistAction.Ask`: the UI asks the user.
    Ask(PathBuf),
    Cancel,
}

/// The paths [`handle_exists_file`] gave that have no file yet: it is written in the background, and another task that
/// wanted the same name meanwhile would overwrite it.
static PROMISED: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());
/// How long a path stays promised when nothing says what became of it. A download can wait for others first.
const PROMISE: Duration = Duration::from_secs(600);

fn promised() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Instant)>> {
    PROMISED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b || crate::sys::FILE_NAMES_IGNORE_CASE && crate::files::comparable_path(&a.to_string_lossy()) == crate::files::comparable_path(&b.to_string_lossy())
}

/// The task a path was given to by [`handle_exists_file`] has written its file, or won't: from now on the disk tells
/// whether the name is free.
pub fn path_settled(path: &Path) {
    promised().retain(|(p, _)| !same_path(p, path));
}

/// `TaskHelpers.HandleExistsFile` without the dialog. The path is the caller's until [`path_settled`].
pub fn handle_exists_file(path: PathBuf, action: FileExistAction) -> ExistingFile {
    let mut promised = promised();
    promised.retain(|(p, at)| at.elapsed() < PROMISE && !p.exists());
    let taken = |path: &Path| path.exists() || promised.iter().any(|(p, _)| same_path(p, path));
    let path = match action {
        FileExistAction::Overwrite => return ExistingFile::Use(path),
        _ if !taken(&path) => path,
        FileExistAction::Ask => return ExistingFile::Ask(path),
        FileExistAction::UniqueName => unique_path(&path, taken),
        FileExistAction::Cancel => return ExistingFile::Cancel,
    };
    promised.push((path.clone(), Instant::now()));
    ExistingFile::Use(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names() {
        let dir = crate::test_support::temp_dir("unique");
        let a = dir.join("shot.png");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(unique_file_path(&a), dir.join("shot (2).png"));
        std::fs::write(dir.join("shot (2).png"), b"x").unwrap();
        assert_eq!(
            unique_file_path(&dir.join("shot (2).png")),
            dir.join("shot (3).png")
        );
        // A sign is part of the name, and a count at the limit does not overflow.
        std::fs::write(dir.join("shot (-3).png"), b"x").unwrap();
        assert_eq!(unique_file_path(&dir.join("shot (-3).png")), dir.join("shot (-3) (2).png"));
        let max = format!("shot ({}).png", u64::MAX);
        std::fs::write(dir.join(&max), b"x").unwrap();
        assert_eq!(unique_file_path(&dir.join(&max)), dir.join(format!("shot ({}) (2).png", u64::MAX)));
    }

    #[test]
    fn a_name_is_not_given_twice_before_its_file_is_there() {
        let dir = crate::test_support::temp_dir("promised");
        let (a, second, third) = (dir.join("shot.png"), dir.join("shot (2).png"), dir.join("shot (3).png"));
        let pick = |action| handle_exists_file(a.clone(), action);
        assert_eq!(pick(FileExistAction::UniqueName), ExistingFile::Use(a.clone()));
        assert_eq!(pick(FileExistAction::UniqueName), ExistingFile::Use(second.clone()));
        assert_eq!(pick(FileExistAction::Ask), ExistingFile::Ask(a.clone()));
        assert_eq!(pick(FileExistAction::Cancel), ExistingFile::Cancel);
        assert_eq!(pick(FileExistAction::Overwrite), ExistingFile::Use(a.clone()));
        // Written: the disk tells. Not written after all: the name is free again.
        std::fs::write(&a, b"x").unwrap();
        path_settled(&a);
        assert_eq!(pick(FileExistAction::UniqueName), ExistingFile::Use(third));
        path_settled(&second);
        assert_eq!(pick(FileExistAction::UniqueName), ExistingFile::Use(second));
        std::fs::remove_file(&a).unwrap();
        assert_eq!(pick(FileExistAction::UniqueName), ExistingFile::Use(a.clone()));
    }

    #[test]
    fn file_name_uses_patterns() {
        let mut config = ApplicationConfig::default();
        let task = TaskSettings::default();
        let name = get_file_name(&mut config, &task, Some("png"), &TaskMetadata::default());
        assert_eq!(name.len(), 14);
        assert!(name.ends_with(".png"));
        let meta = TaskMetadata {
            window_title: Some("Title".into()),
            process_name: Some("notepad".into()),
            ..Default::default()
        };
        assert!(get_file_name(&mut config, &task, None, &meta).starts_with("notepad_"));
    }

    #[test]
    fn file_name_parser_wires_the_custom_time_zone() {
        let config = ApplicationConfig::default();
        let mut task = TaskSettings::default();
        task.upload_settings.as_mut().unwrap().use_custom_time_zone = true;
        task.upload_settings.as_mut().unwrap().custom_time_zone =
            crate::name_parser::TimeZone::parse("Asia/Tokyo");
        // On: the zone the task chose names the file, as in TaskHelpers.GetFileName.
        let p = file_name_parser(&config, &task, &TaskMetadata::default());
        assert_eq!(
            p.custom_time_zone,
            Some(crate::name_parser::TimeZone::parse("Asia/Tokyo"))
        );
        // Off: a stored zone is not used.
        task.upload_settings.as_mut().unwrap().use_custom_time_zone = false;
        let p = file_name_parser(&config, &task, &TaskMetadata::default());
        assert_eq!(p.custom_time_zone, None);
    }

    #[test]
    fn window_pattern_needs_every_window_value() {
        let mut config = ApplicationConfig::default();
        let task = TaskSettings::default();
        // Title known, process unknown (a platform that can't name it): the normal pattern, no literal tokens.
        let meta = TaskMetadata { window_title: Some("Title".into()), ..Default::default() };
        let name = get_file_name(&mut config, &task, Some("png"), &meta);
        assert!(!name.contains('%'), "{name}");
        assert_eq!(name.len(), 14, "{name}");
        // Neither known.
        let name = get_file_name(&mut config, &task, Some("png"), &TaskMetadata::default());
        assert!(!name.contains('%'), "{name}");
        // An empty process name counts as unknown.
        let meta = TaskMetadata { window_title: Some("Title".into()), process_name: Some(String::new()), ..Default::default() };
        assert!(!get_file_name(&mut config, &task, None, &meta).contains('%'));
        // Both known: named after the app, then the random part.
        let meta = TaskMetadata { window_title: Some("Mozilla".into()), process_name: Some("firefox".into()), ..Default::default() };
        let name = get_file_name(&mut config, &task, Some("png"), &meta);
        assert!(name.starts_with("firefox_") && name.ends_with(".png") && !name.contains('%'), "{name}");
    }

    #[test]
    fn window_title_pattern_without_a_title_is_not_used() {
        let mut config = ApplicationConfig::default();
        let mut task = TaskSettings::default();
        task.upload_settings.as_mut().unwrap().name_format_pattern_active_window = "%t_%pn".into();
        let meta = TaskMetadata { process_name: Some("firefox".into()), ..Default::default() };
        assert!(!get_file_name(&mut config, &task, None, &meta).contains('%'));
        let meta = TaskMetadata { window_title: Some("Page".into()), process_name: Some("firefox".into()), ..Default::default() };
        assert_eq!(get_file_name(&mut config, &task, None, &meta), "Page_firefox");
    }

    #[test]
    fn window_sub_folder_falls_back_without_a_process_name() {
        let paths = AppPaths { personal_folder: std::env::temp_dir().join("sharex-pn-test"), portable: false, sandbox: false };
        let mut config = ApplicationConfig::default();
        config.save_image_sub_folder_pattern_window = "%pn".into();
        let task = TaskSettings::default();
        let meta = TaskMetadata { window_title: Some("Page".into()), ..Default::default() };
        let folder = get_screenshots_folder(&paths, &config, &task, &meta);
        assert!(!folder.strip_prefix(&paths.personal_folder).unwrap().to_string_lossy().contains('%'), "{folder:?}");
        let meta = TaskMetadata { window_title: Some("Page".into()), process_name: Some("firefox".into()), ..Default::default() };
        assert!(get_screenshots_folder(&paths, &config, &task, &meta).ends_with("firefox"));
    }
}
