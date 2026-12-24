//! The running watch folders (`WatchFolderManager`, `WatchFolder`): a watcher for every folder of the default task
//! settings and of each hotkey whose Watch folders are on, rebuilt whenever those settings change ([`sync`]). A new
//! file that passes the folder's filter and settles (`sharex_core::watch_folder`) is moved to the screenshots folder
//! when the folder asks for it, then uploaded with the task's settings (`UploadManager.UploadFile`).

use sharex_core::files::file_name;
use crate::state::AppState;
use gpui::{App, Global};
use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecursiveMode, Watcher};
use sharex_core::settings::TaskSettings;
use sharex_core::task_helpers::{self, ExistingFile, TaskMetadata};
use sharex_core::watch_folder::{self, DuplicateEvents, WatchFolderSettings};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Whose settings a folder belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Default,
    Hotkey(usize),
}

struct WatchFolders {
    /// The folders being watched, with their owners: what [`sync`] compares against.
    folders: Vec<(Owner, WatchFolderSettings)>,
    /// Bumped on every rebuild, so an event from a watcher that is gone is dropped.
    generation: u64,
    watchers: Vec<notify::RecommendedWatcher>,
    events: async_channel::Sender<(u64, usize, PathBuf)>,
    duplicates: DuplicateEvents,
}

impl Global for WatchFolders {}

/// The folders the settings ask to watch now (`UpdateWatchFolders`): the default task settings' and each hotkey's,
/// where Watch folders is on.
fn wanted(cx: &App) -> Vec<(Owner, WatchFolderSettings)> {
    let state = AppState::get(cx);
    let mut out = Vec::new();
    let defaults = &state.config.default_task_settings;
    if defaults.watch_folder_enabled {
        out.extend(defaults.watch_folder_list.iter().cloned().map(|f| (Owner::Default, f)));
    }
    for (i, hotkey) in state.hotkeys.hotkeys.iter().enumerate() {
        if hotkey.task_settings.watch_folder_enabled {
            out.extend(hotkey.task_settings.watch_folder_list.iter().cloned().map(|f| (Owner::Hotkey(i), f)));
        }
    }
    out
}

/// Starts watching at startup (`ApplicationSettingsRuntime`: `UpdateWatchFolders`).
pub fn start(cx: &mut App) {
    if cx.has_global::<WatchFolders>() {
        return sync(cx);
    }
    let (sender, receiver) = async_channel::unbounded::<(u64, usize, PathBuf)>();
    cx.set_global(WatchFolders { folders: Vec::new(), generation: 0, watchers: Vec::new(), events: sender, duplicates: DuplicateEvents::default() });
    // Created files, from the watcher threads.
    cx.spawn(async move |cx| {
        while let Ok((generation, index, path)) = receiver.recv().await {
            cx.update(|cx| created(generation, index, path, cx));
        }
    })
    .detach();
    sync(cx);
}

/// Whether an event is `FileSystemWatcher.Created`. With `inotify` a file moved into the folder from elsewhere is only the
/// second half of a rename; `moved_from` keeps the first half, which a rename inside the folder has too.
fn is_created(kind: EventKind, tracker: Option<usize>, moved_from: &mut Option<usize>, inotify: bool) -> bool {
    match kind {
        EventKind::Create(_) => true,
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            *moved_from = tracker;
            false
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) if inotify => tracker.is_none() || *moved_from != tracker,
        _ => false,
    }
}

/// Watches what the settings ask for now, when that changed (`AddWatchFolder`, `RemoveWatchFolder`,
/// `UpdateWatchFolderState`).
pub fn sync(cx: &mut App) {
    if !cx.has_global::<WatchFolders>() {
        return;
    }
    let wanted = wanted(cx);
    if cx.global::<WatchFolders>().folders == wanted {
        return;
    }
    let state = cx.global_mut::<WatchFolders>();
    state.generation += 1;
    state.watchers.clear();
    let generation = state.generation;
    for (index, (_, folder)) in wanted.iter().enumerate() {
        let path = folder.folder();
        if folder.folder_path.is_empty() || !path.is_dir() {
            continue;
        }
        let events = state.events.clone();
        let mut moved_from = None;
        let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            // `FileSystemWatcher.Created`.
            if let Ok(event) = result
                && is_created(event.kind, event.attrs.tracker(), &mut moved_from, cfg!(target_os = "linux"))
            {
                for path in event.paths {
                    let _ = events.send_blocking((generation, index, path));
                }
            }
        });
        let mode = if folder.include_subdirectories { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        match watcher {
            Ok(mut w) => match w.watch(&path, mode) {
                Ok(()) => state.watchers.push(w),
                Err(e) => log::warn!("watching {} failed: {e}", path.display()),
            },
            Err(e) => log::warn!("watching {} failed: {e}", path.display()),
        }
    }
    log::info!("watching {} folder(s)", state.watchers.len());
    state.folders = wanted;
}

/// `fileWatcher_Created`: a file that passes the filter and isn't a duplicate waits, on a thread of its own, until it
/// has settled, then is handed on.
fn created(generation: u64, index: usize, path: PathBuf, cx: &mut App) {
    let state = cx.global_mut::<WatchFolders>();
    if generation != state.generation {
        return;
    }
    let Some((owner, folder)) = state.folders.get(index).cloned() else { return };
    let name = file_name(&path);
    if !folder.takes(&name) || !state.duplicates.is_new(&path, Instant::now()) {
        return;
    }
    // The owner's settings now: a hotkey moved while the file settles is another index by then.
    let Some(task) = task_settings(owner, cx) else { return };
    let (sender, receiver) = async_channel::bounded(1);
    let file = path.clone();
    std::thread::spawn(move || {
        let complete = watch_folder::wait_until_complete(|| watch_folder::unlocked_size(&file), std::thread::sleep);
        let _ = sender.send_blocking(complete);
    });
    cx.spawn(async move |cx| {
        if let Ok(true) = receiver.recv().await {
            cx.update(|cx| ready(task, folder, path, cx));
        }
    })
    .detach();
}

/// The task settings of the folder's owner, resolved (`TaskSettings.GetSafeTaskSettings`).
fn task_settings(owner: Owner, cx: &App) -> Option<TaskSettings> {
    let state = AppState::get(cx);
    match owner {
        Owner::Default => Some(state.default_task_settings()),
        Owner::Hotkey(i) => state.hotkeys.hotkeys.get(i).map(|h| state.resolve(&h.task_settings)),
    }
}

/// Whether a watched file should be moved into the screenshots folder before uploading; skipped in `-sandbox` mode so
/// nothing is written into the user's personal folder.
fn should_move_to_screenshots_folder(folder: &WatchFolderSettings, sandbox: bool) -> bool {
    !sandbox && folder.move_files_to_screenshots_folder
}

/// The trigger: moved to the screenshots folder when the folder asks for it, then uploaded.
fn ready(task: TaskSettings, folder: WatchFolderSettings, path: PathBuf, cx: &mut App) {
    if !should_move_to_screenshots_folder(&folder, AppState::get(cx).paths.sandbox) {
        return crate::upload_jobs::upload_file(path, task, cx);
    }
    let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    let target = {
        let state = AppState::get(cx);
        let screenshots = task_helpers::get_screenshots_folder(&state.paths, &state.config, &task, &TaskMetadata::default());
        task_helpers::handle_exists_file(screenshots.join(name), task.image().file_exist_action)
    };
    match target {
        ExistingFile::Use(dest) => move_and_upload(path, dest, task, cx),
        ExistingFile::Ask(dest) => {
            let answer = crate::file_exist_window::ask(dest, cx);
            cx.spawn(async move |cx| {
                if let Ok(Some(dest)) = answer.recv().await {
                    cx.update(|cx| move_and_upload(path, dest, task, cx));
                }
            })
            .detach();
        }
        ExistingFile::Cancel => {}
    }
}

/// `File.Move`: a rename, or a copy and a delete across volumes. As with `MoveFileEx`, a file that was copied but can't be
/// deleted counts as moved, so that it is still uploaded; a copy that failed leaves nothing behind.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let existed = to.exists();
    if let Err(e) = std::fs::copy(from, to) {
        if !existed {
            let _ = std::fs::remove_file(to);
        }
        return Err(e);
    }
    if let Err(e) = std::fs::remove_file(from) {
        log::warn!("{} was copied to {} but can't be deleted: {e}", from.display(), to.display());
    }
    Ok(())
}

/// `File.Move` ([`move_file`]), then the upload of the moved file. The move runs off the UI
/// thread: across volumes it copies the whole file, which can be a video of gigabytes.
pub(crate) fn move_and_upload(from: PathBuf, to: PathBuf, task: TaskSettings, cx: &mut App) {
    let target = to.clone();
    let moving = cx.background_executor().spawn(async move {
        if let Some(dir) = target.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        move_file(&from, &target).map_err(|e| (from, e))
    });
    cx.spawn(async move |cx| {
        let moved = moving.await;
        cx.update(|cx| match moved {
            Ok(()) => crate::upload_jobs::upload_file(to, task, cx),
            Err((from, e)) => {
                log::warn!("moving {} to the screenshots folder failed: {e}", from.display());
                // The file is not uploaded, so the user has to know.
                crate::notification::show_error(&format!("{}\n\n{e}", from.display()), cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_moved_in_counts_as_created() {
        let name = |mode| EventKind::Modify(ModifyKind::Name(mode));
        let mut from = None;
        assert!(is_created(EventKind::Create(notify::event::CreateKind::File), None, &mut from, false));
        // Out of another folder on Linux: only the second half arrives.
        assert!(is_created(name(RenameMode::To), Some(7), &mut from, true));
        // Renamed inside the folder.
        assert!(!is_created(name(RenameMode::From), Some(8), &mut from, true));
        assert!(!is_created(name(RenameMode::To), Some(8), &mut from, true));
        // Windows reports a file moved in as created, and this only for a rename.
        assert!(!is_created(name(RenameMode::To), None, &mut from, false));
    }

    #[test]
    fn watch_folders_start_off() {
        // A folder in the list is only watched once Watch folders is turned on (`WatchFolderEnabled`).
        let mut defaults = TaskSettings::default();
        defaults.watch_folder_list = vec![WatchFolderSettings { folder_path: "C:\\in".into(), ..Default::default() }];
        assert!(!defaults.watch_folder_enabled);
    }

    #[test]
    fn sandbox_mode_does_not_move_watched_files_to_screenshots_folder() {
        let folder = WatchFolderSettings { move_files_to_screenshots_folder: true, ..Default::default() };
        assert!(should_move_to_screenshots_folder(&folder, false));
        assert!(!should_move_to_screenshots_folder(&folder, true));
    }

    #[test]
    fn a_file_is_moved_and_a_failed_move_leaves_nothing_behind() {
        let dir = sharex_test_support::temp_dir("watch-move");
        let (from, to, other) = (dir.join("from.txt"), dir.join("to.txt"), dir.join("other.txt"));
        std::fs::write(&from, "text").unwrap();
        move_file(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "text");
        assert!(move_file(&from, &other).is_err());
        assert!(!other.exists());
    }
}
