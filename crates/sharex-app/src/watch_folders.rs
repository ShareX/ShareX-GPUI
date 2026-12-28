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
use std::time::{Duration, Instant};

/// Whose settings a folder belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Default,
    Hotkey(usize),
}

struct WatchFolders {
    /// The folders being watched, with their owners: what [`sync`] compares against.
    folders: Vec<(Owner, WatchFolderSettings)>,
    /// Which of them were there when they were last looked at: only those are watched.
    there: Vec<bool>,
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
    cx.set_global(WatchFolders { folders: Vec::new(), there: Vec::new(), generation: 0, watchers: Vec::new(), events: sender, duplicates: DuplicateEvents::default() });
    // Created files, from the watcher threads.
    cx.spawn(async move |cx| {
        while let Ok((generation, index, path)) = receiver.recv().await {
            cx.update(|cx| created(generation, index, path, cx));
        }
    })
    .detach();
    sync(cx);
    look_again(cx);
}

/// How often it is looked whether a watch folder came or went.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// Starts to watch a folder that comes later (on a network drive that connects after ShareX started, or a USB drive), and
/// again one that went away and came back, whose watcher is dead. The C# app watches those that are there when it starts.
fn look_again(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(LOOK_AGAIN).await;
            let (generation, folders) = cx.update(|cx| {
                let state = cx.global::<WatchFolders>();
                (state.generation, state.folders.clone())
            });
            if folders.is_empty() {
                continue;
            }
            // Not on the UI thread: a drive that is gone can take long to say so.
            let there = cx.background_executor().spawn(async move { are_there(&folders) }).await;
            cx.update(|cx| {
                let state = cx.global::<WatchFolders>();
                if state.generation == generation && state.there != there {
                    let folders = state.folders.clone();
                    watch(folders, there, cx);
                }
            });
        }
    })
    .detach();
}

/// Which of the folders are there now.
fn are_there(folders: &[(Owner, WatchFolderSettings)]) -> Vec<bool> {
    folders.iter().map(|(_, folder)| !folder.folder_path.is_empty() && folder.folder().is_dir()).collect()
}

/// The first halves of the renames in a folder. A file moved into the folder from elsewhere is only the second half of a
/// rename on Linux and macOS, while a rename inside the folder has both.
#[derive(Default)]
struct Renames {
    /// `inotify`'s cookie of the last first half.
    tracker: Option<usize>,
    /// When FSEvents last reported a name that is gone.
    gone: Option<Instant>,
}

impl Renames {
    /// How soon the second half follows the first with FSEvents, which delivers them together.
    const PAIR: Duration = Duration::from_millis(100);

    /// Whether an event is `FileSystemWatcher.Created`. FSEvents doesn't tell the halves of a rename apart
    /// (`RenameMode::Any`): as in .NET, `exists` does, being false for the old name.
    fn is_created(&mut self, kind: EventKind, tracker: Option<usize>, inotify: bool, now: Instant, exists: impl FnOnce() -> bool) -> bool {
        match kind {
            EventKind::Create(_) => true,
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                self.tracker = tracker;
                false
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::To)) if inotify => tracker.is_none() || self.tracker != tracker,
            EventKind::Modify(ModifyKind::Name(RenameMode::Any)) => {
                if exists() {
                    self.gone.take().is_none_or(|at| now.duration_since(at) > Self::PAIR)
                } else {
                    self.gone = Some(now);
                    false
                }
            }
            _ => false,
        }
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
    let there = are_there(&wanted);
    watch(wanted, there, cx);
}

/// Watches the `folders` that are `there`, in place of what was watched before.
fn watch(folders: Vec<(Owner, WatchFolderSettings)>, there: Vec<bool>, cx: &mut App) {
    let state = cx.global_mut::<WatchFolders>();
    state.generation += 1;
    state.watchers.clear();
    let generation = state.generation;
    for (index, (_, folder)) in folders.iter().enumerate().filter(|(index, _)| there[*index]) {
        let path = folder.folder();
        // Not a sender of its own: a watcher's thread that ends after everything else would close the channel, and so wake
        // the task that reads it from there.
        let events = state.events.downgrade();
        let mut renames = Renames::default();
        let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            // `FileSystemWatcher.Created`.
            if let Ok(event) = result
                && renames.is_created(event.kind, event.attrs.tracker(), cfg!(target_os = "linux"), Instant::now(), || event.paths.iter().any(|p| p.exists()))
            {
                let Some(events) = events.upgrade() else { return };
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
    (state.folders, state.there) = (folders, there);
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
        let moved = move_file(&from, &target).map_err(|e| (from, e));
        task_helpers::path_settled(&target);
        moved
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

    /// A folder on a drive that isn't connected yet when ShareX starts, or goes away meanwhile.
    #[gpui::test]
    fn a_folder_that_comes_later_is_watched(cx: &mut gpui::TestAppContext) {
        let dir = crate::test_support::temp_dir("watch-later");
        let folder = dir.join("later");
        cx.update(|cx| {
            let mut state = AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
            let task = &mut state.config.default_task_settings;
            task.watch_folder_enabled = true;
            task.watch_folder_list = vec![WatchFolderSettings { folder_path: folder.to_string_lossy().into_owned(), ..Default::default() }];
            cx.set_global(state);
            start(cx);
        });
        let watched = |cx: &mut gpui::TestAppContext| {
            cx.executor().advance_clock(LOOK_AGAIN);
            cx.run_until_parked();
            cx.update(|cx| {
                let state = cx.global::<WatchFolders>();
                (state.watchers.len(), state.generation)
            })
        };
        let (none, first) = watched(cx);
        assert_eq!((none, watched(cx)), (0, (0, first)), "nothing changed");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(watched(cx), (1, first + 1));
        assert_eq!(watched(cx), (1, first + 1));
        assert_eq!(cx.update(|cx| cx.global::<WatchFolders>().events.sender_count()), 1, "the watcher's thread doesn't keep the channel open");
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(watched(cx), (0, first + 2));
    }

    #[test]
    fn a_file_moved_in_counts_as_created() {
        let name = |mode| EventKind::Modify(ModifyKind::Name(mode));
        let now = Instant::now();
        let mut renames = Renames::default();
        assert!(renames.is_created(EventKind::Create(notify::event::CreateKind::File), None, false, now, || true));
        // Out of another folder on Linux: only the second half arrives.
        assert!(renames.is_created(name(RenameMode::To), Some(7), true, now, || true));
        // Renamed inside the folder.
        assert!(!renames.is_created(name(RenameMode::From), Some(8), true, now, || false));
        assert!(!renames.is_created(name(RenameMode::To), Some(8), true, now, || true));
        // Windows reports a file moved in as created, and this only for a rename.
        assert!(!renames.is_created(name(RenameMode::To), None, false, now, || true));
    }

    #[test]
    fn a_file_moved_in_on_macos_counts_as_created() {
        let any = EventKind::Modify(ModifyKind::Name(RenameMode::Any));
        let now = Instant::now();
        let mut renames = Renames::default();
        // Out of another folder: one event, with a name that exists.
        assert!(renames.is_created(any, None, false, now, || true));
        // Renamed inside the folder: the old name, then the new one.
        assert!(!renames.is_created(any, None, false, now, || false));
        assert!(!renames.is_created(any, None, false, now, || true));
        // The rename is over, so the next file is a new one.
        assert!(renames.is_created(any, None, false, now, || true));
        // One moved out, and later another moved in.
        assert!(!renames.is_created(any, None, false, now, || false));
        assert!(renames.is_created(any, None, false, now + Duration::from_secs(1), || true));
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
