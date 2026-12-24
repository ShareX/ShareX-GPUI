//! Opens the history windows (`TaskHelpers.OpenHistory`) with the application's actions for their items.

use crate::state::AppState;
use gpui::App;
use sharex_history_ui::HistoryServices;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const MAX_PREVIEW_BYTES: usize = 64 * 1024 * 1024;

fn download_preview_image(proxy: Option<sharex_uploaders::http::ProxySettings>, url: &str, cancel: Arc<AtomicBool>) -> anyhow::Result<Vec<u8>> {
    let job = sharex_uploaders::Job { cancel, proxy, ..Default::default() };
    sharex_uploaders::http::download_bytes(&job, url, MAX_PREVIEW_BYTES)
}

/// History's Upload file. With uploads off (`TaskHelpers.IsUploadAllowed`) it shows the refusal and stops there:
/// no task and no history entry, as the upload job's own refusal would still add both (#1550).
fn upload_history_file(path: &std::path::Path, cx: &mut App) {
    if !crate::upload::is_upload_allowed(cx) {
        return;
    }
    let task = AppState::get(cx).default_task_settings();
    crate::upload_jobs::upload_file(path.to_path_buf(), task, cx);
}

/// The actions `TaskHelpers.OpenHistory` gives both windows. The windows hide an action that is not given.
fn services() -> HistoryServices {
    HistoryServices {
        // `UploadManager.UploadFile(filePath)`: a file upload task with the default task settings; the window stays
        // as it is until it is refreshed.
        upload_file: Some(Rc::new(upload_history_file)),
        edit_image: Some(Rc::new(crate::jobs::annotate_image_from_file)),
        // `OpenPhotoEditor(filePath)`.
        edit_image_in_photo_editor: Some(Rc::new(|path, cx| crate::photo_editor::open(vec![path.to_path_buf()], None, None, cx))),
        analyze_image: Some(Rc::new(|path, cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::analyze_image_window::show(Some(path.to_path_buf()), &task, cx);
        })),
        // `OpenAnimatedGifTrimmer(filePath)`: the default task settings.
        trim_animated_gif: Some(Rc::new(|path, cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::animated_gif_trimmer_window::show(Some(path.to_path_buf()), task, cx);
        })),
        edit_video: Some(Rc::new(|path, cx| crate::video_editor::open(vec![path.to_path_buf()], None, cx))),
        edit_audio: Some(Rc::new(|path, cx| crate::audio_editor::open(vec![path.to_path_buf()], None, cx))),
        // `OpenVideoTrimmer(inputFilePath: filePath)`: the default task settings.
        trim_video: Some(Rc::new(|path, cx| crate::video_trimmer::open(Some(path.to_path_buf()), None, cx))),
        pin_to_screen: Some(Rc::new(|path, cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::pin_to_screen::pin_file(path, &task, cx);
        })),
        // `ImageViewerWindowIntegration.ShowImage(filePaths, selectedIndex, owner)`.
        show_images: Some(Rc::new(crate::image_viewer::show_files)),
        // The proxy settings as they are when a preview is asked for: the window may stay open while they change.
        download_image: Some(Rc::new(|cx| {
            let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
            Arc::new(move |url, cancel| download_preview_image(proxy.clone(), url, cancel))
        })),
    }
}

/// The history database path (`AppPaths.HistoryFilePath`), or `None` in `-sandbox` mode so opening history never
/// creates or mutates `History.db` inside the user's personal folder.
fn history_db_path(paths: &sharex_core::AppPaths) -> Option<std::path::PathBuf> {
    (!paths.sandbox).then(|| paths.history_file())
}

pub fn open_history(cx: &mut App) {
    let state = AppState::get(cx);
    let Some(db) = history_db_path(&state.paths) else {
        log::info!("Sandbox mode: history is disabled");
        return;
    };
    let settings = state.config.history_settings.clone();
    let services = services();
    let result = sharex_history_ui::open_history_window(db, settings, services, |s, cx| AppState::get_mut(cx).config.history_settings = s, cx);
    sharex_ui::when_open(result, cx, |opened, _| {
        if let Err(e) = opened {
            log::error!("{e:#}");
        }
    });
}

pub fn open_image_history(cx: &mut App) {
    let state = AppState::get(cx);
    let Some(db) = history_db_path(&state.paths) else {
        log::info!("Sandbox mode: image history is disabled");
        return;
    };
    let settings = state.config.image_history_settings.clone();
    let services = services();
    let result = sharex_history_ui::open_image_history_window(db, settings, services, |s, cx| AppState::get_mut(cx).config.image_history_settings = s, cx);
    sharex_ui::when_open(result, cx, |opened, _| {
        if let Err(e) = opened {
            log::error!("{e:#}");
        }
    });
}

/// `TaskHelpers.OpenStats`: the Share button runs the default task's after capture tasks on the picture of the page.
pub fn open_stats(cx: &mut App) {
    let Some(db) = history_db_path(&AppState::get(cx).paths) else {
        log::info!("Sandbox mode: history stats are disabled");
        return;
    };
    let share: sharex_history_ui::ShareImage = Rc::new(|image, cx| {
        let task = AppState::get(cx).default_task_settings();
        let metadata = sharex_core::task_helpers::TaskMetadata { process_name: Some("ShareX".into()), ..Default::default() };
        crate::tasks::run_capture_task(image, metadata, task, cx);
    });
    sharex_history_ui::open_stats_window(db, Some(share), cx);
}

#[cfg(test)]
mod tests {
    use super::{download_preview_image, upload_history_file};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn download_preview_image_returns_bytes_and_respects_cancel() {
        let payload = b"png-bytes".to_vec();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = payload.clone();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
            }
        });

        let url = format!("http://127.0.0.1:{}/shot.png", addr.port());
        let got = download_preview_image(None, &url, Arc::new(AtomicBool::new(false))).unwrap();
        assert_eq!(got, payload);
        handle.join().unwrap();

        let err = download_preview_image(None, "http://127.0.0.1:1/shot.png", Arc::new(AtomicBool::new(true))).unwrap_err();
        assert!(err.to_string().contains("cancelled"));
    }

    #[test]
    fn sandbox_mode_has_no_history_db_path() {
        let dir = std::path::PathBuf::from("/tmp/sharex-history-sandbox");
        let sandbox = sharex_core::AppPaths { personal_folder: dir.clone(), portable: false, sandbox: true };
        assert_eq!(super::history_db_path(&sandbox), None);
        let normal = sharex_core::AppPaths { sandbox: false, ..sandbox };
        assert_eq!(super::history_db_path(&normal), Some(dir.join("History.db")));
    }

    /// Runs History's Upload file on a 2 MB file with the large file warning at 1 MB, so that an allowed upload stops at
    /// the confirmation window and sends nothing. Returns the tasks in the main window and the next task id.
    fn upload_file_with(policy: bool, setting: bool) -> (usize, u64) {
        crate::upload::with_disable_upload_policy_for_test(policy, || {
            let dir = sharex_test_support::temp_dir(format!("history-upload-{policy}-{setting}"));
            let file = dir.join("data.bin");
            std::fs::write(&file, vec![0u8; 2 * 1024 * 1024]).unwrap();
            let state = {
                let mut s = crate::state::AppState::load(sharex_core::AppPaths { personal_folder: dir.join("settings"), portable: false, sandbox: true });
                s.config.disable_upload = setting;
                s.config.show_large_file_size_warning = 1;
                s
            };
            let (platform, _titles) = crate::sys::test_platform::SilentStartupPlatform::new();
            let result = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
            let out = result.clone();
            sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
                cx.set_global(state);
                crate::theme::apply(cx);
                sharex_l10n::set_language("en");
                upload_history_file(&file, cx);
                let state = crate::state::AppState::get(cx);
                out.set((state.tasks.len(), state.next_task_id));
            });
            let _ = std::fs::remove_dir_all(&dir);
            result.get()
        })
    }

    /// #1550: with uploads off (the setting, the system policy, or both), History's Upload file adds no task, and so no
    /// history entry; the refusal box is all that shows.
    #[test]
    fn upload_file_with_uploads_off_adds_no_task() {
        for (policy, setting) in [(false, true), (true, false), (true, true)] {
            assert_eq!(upload_file_with(policy, setting), (0, 1), "policy {policy}, setting {setting}");
        }
    }

    /// The control: with uploads allowed the same file makes one task (it waits at the large file warning).
    #[test]
    fn upload_file_with_uploads_allowed_adds_one_task() {
        assert_eq!(upload_file_with(false, false), (1, 2));
    }
}
