//! Windows that exist once at a time open once however fast they are asked for (#1623 §2).
//!
//! GPUI Fast opens a window from a task, on a later turn of the main thread, so a window's handle is kept only then.
//! Two requests in one turn (a double click on a tray entry, a hotkey pressed twice, a second launch forwarded while
//! the first request waits) both found no window and each opened one. The tests ask twice in one turn, on the
//! headless platform that records every window it is asked to open.

use crate::state::AppState;
use gpui::App;
use sharex_core::AppPaths;
use sharex_core::settings::TaskSettings;

/// A window's name and what asks for it.
type Opener = (&'static str, fn(&mut App));

/// The windows asked twice, by name: each opens with the settings of a fresh sandbox and no other state.
fn windows() -> Vec<Opener> {
    #[allow(unused_mut)]
    let mut windows: Vec<Opener> = vec![
        ("about", crate::about_window::show),
        ("debug log", crate::debug_log_window::show),
        ("display diagnostics", crate::display_diagnostics_window::show),
        ("network monitor", crate::network_monitor_window::show),
        ("hotkey settings", crate::hotkey_settings::open),
        ("application settings", crate::app_settings::open),
        ("mouse highlighter", crate::mouse_highlighter_settings::show),
        ("destination settings", crate::destination_settings::open),
        ("custom uploader settings", crate::custom_uploader_settings::open),
        ("quick task menu editor", crate::quick_task_menu_editor::open),
        ("main window", |cx| {
            let _ = crate::main_window::open(cx);
        }),
        // The tray icon's click, the Open ShareX entry, its hotkey and a second launch all come here.
        ("main window, shown", crate::main_window::activate),
        ("drag and drop upload", |cx| crate::drag_drop_upload::show(None, cx)),
        ("auto capture", |cx| crate::auto_capture_window::show(TaskSettings::default(), cx)),
        ("scrolling capture", |cx| crate::scrolling_capture_window::start_stop(TaskSettings::default(), cx)),
        ("image effects presets", |cx| crate::image_effects_window::show_presets(None, cx)),
        ("clipboard upload", |cx| crate::upload_dialogs::show_clipboard_upload(TaskSettings::default(), cx)),
        ("actions toolbar", crate::actions_toolbar::show),
        ("actions toolbar editor", |cx| crate::actions_toolbar_editor::open(None, None, |_| {}, |_| {}, cx)),
        ("response window", |cx| crate::response_window::show(sharex_uploaders::UploadResult::default(), cx)),
        ("update window", |cx| {
            let release = crate::update_check::Release {
                repo: sharex_updater::manifest::REPO.into(),
                tag_name: "v99.0.0".into(),
                html_url: String::new(),
                body: String::new(),
                prerelease: false,
                draft: false,
                published_at: String::new(),
                has_manifest: false,
            };
            crate::update_check::show(release, cx)
        }),
        ("photo editor", |cx| {
            crate::photo_editor::open_in_front(cx, |cx| sharex_photo_editor_ui::show(Default::default(), Vec::new(), None, cx));
        }),
    ];
    #[cfg(feature = "routes-ui")]
    windows.push(("destination routes", crate::destination_routes::open));
    windows
}

/// Runs `requests` in the first turn of an application on the recording platform, and returns the number of windows
/// the platform was asked to open.
fn opened_by(label: &str, requests: impl FnOnce(&mut App) + 'static) -> usize {
    let dir = std::env::temp_dir().join(format!("sharex-single-instance-{}-{}", std::process::id(), label.replace(' ', "-")));
    let _ = std::fs::remove_dir_all(&dir);
    let state = AppState::load(AppPaths { personal_folder: dir.clone(), portable: false, sandbox: true });
    let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
    gpui::Application::with_platform(platform).run(move |cx| {
        cx.set_global(state);
        crate::theme::apply(cx);
        sharex_l10n::set_language("en");
        requests(cx);
    });
    let _ = std::fs::remove_dir_all(&dir);
    // Bound first: the borrow must end before `opened_titles` does.
    #[allow(clippy::let_and_return)]
    let opened = opened_titles.borrow().len();
    opened
}

/// Two requests in one turn open one window, not two.
#[test]
fn two_requests_in_one_turn_open_one_window() {
    let mut wrong = Vec::new();
    for (name, show) in windows() {
        let opened = opened_by(name, move |cx| {
            show(cx);
            show(cx);
        });
        if opened != 1 {
            wrong.push(format!("{name}: {opened} opened"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The control: one request opens one window, so the count above is of windows asked for, not of something else.
#[test]
fn one_request_opens_one_window() {
    for (name, show) in windows() {
        assert_eq!(opened_by(name, show), 1, "{name}");
    }
}

/// Waits `turns` turns of the main thread's queue, a turn being every task queued before it running once.
async fn turns(count: usize) {
    for _ in 0..count {
        let mut yielded = false;
        std::future::poll_fn(|task| {
            if yielded {
                std::task::Poll::Ready(())
            } else {
                yielded = true;
                task.waker().wake_by_ref();
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

/// A window that could not open is no longer waited for: asking again, once the first request has failed, tries again.
#[test]
fn a_failed_open_is_tried_again_by_the_next_request() {
    for (name, show) in windows() {
        assert_eq!(
            opened_by(name, move |cx| {
                show(cx);
                cx.spawn(async move |cx| {
                    turns(20).await;
                    cx.update(show);
                })
                .detach();
            }),
            2,
            "{name}"
        );
    }
}
