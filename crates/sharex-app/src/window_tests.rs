//! Opens the app's windows, each in a test of its own, on GPUI's test platform and draws them at several sizes, to
//! catch a window that panics as it opens, is drawn or closes. The state is a sandbox's, which saves nothing and has no
//! updates to look for.

use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::{point, px, size, App, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use image::RgbaImage;
use sharex_core::settings::TaskSettings;
use sharex_core::{AppPaths, TaskStatus, TaskViewMode};
use sharex_ui::settings::SettingsView;
use sharex_uploaders::{DataKind, UploadResult};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Every control of the window has a name, or a screen reader only says what kind of control it is. `page` says which
/// page of the window is shown.
fn assert_named(page: &str, window: &mut VisualTestContext) {
    let tree = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.debug_a11y_tree_json().expect("the window has a tree")
    });
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    const CONTROLS: [&str; 13] =
        ["Button", "CheckBox", "RadioButton", "Switch", "TextInput", "MultilineTextInput", "PasswordInput", "SpinButton", "Slider", "ComboBox", "ListBoxOption", "TreeItem", "MenuItem"];
    for node in tree["nodes"].as_object().unwrap().values() {
        let (role, name) = (node["aria"]["role"].as_str().unwrap_or_default(), node["aria"]["label"].as_str().unwrap_or_default());
        assert!(!CONTROLS.contains(&role) || !name.trim().is_empty(), "a {role} without a name on page {page:?}: {} at {}", node["element_id"], node["source_location"]);
    }
}

fn check(show: fn(&mut App), closes: bool, cx: &mut TestAppContext) {
    // Some windows load on threads of their own.
    cx.executor().allow_parking();
    let dir = crate::test_support::temp_dir("window-tests");
    cx.update(|cx| {
        gpui::init(cx);
        sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        let mut state = AppState::load(AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
        state.config.auto_check_update = false;
        cx.set_global(state);
    });
    cx.update(show);
    cx.run_until_parked();
    // A window that loads its picture first opens when a thread of its own is done.
    let started = Instant::now();
    while cx.windows().is_empty() && started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);
    let mut window = VisualTestContext::from_window(windows[0], cx);
    // As with a screen reader running.
    window.simulate_accessibility_activation();
    window.simulate_resize(size(px(1400.0), px(2400.0)));
    window.run_until_parked();
    assert_named("", &mut window);
    // Each at another scale of the display, too.
    for (w, h, scale) in [(900.0, 700.0, 1.0), (200.0, 120.0, 1.25), (2600.0, 1500.0, 1.5)] {
        window.simulate_scale_factor_change(scale);
        window.simulate_resize(size(px(w), px(h)));
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        // Over everything, with the wheel turned, but nothing is clicked: that could start something.
        for (x, y) in (0..12).flat_map(|x| (0..8).map(move |y| (x, y))) {
            let at = point(px(w * (x as f32 + 0.5) / 12.0), px(h * (y as f32 + 0.5) / 8.0));
            window.simulate_mouse_move(at, None, Modifiers::none());
            let delta = ScrollDelta::Lines(point(0.0, if x % 2 == 0 { -3.0 } else { 3.0 }));
            window.simulate_event(ScrollEvent { position: at, delta, ..Default::default() });
        }
        for key in ["tab", "shift-tab"] {
            for _ in 0..40 {
                window.simulate_keystrokes(key);
            }
        }
    }
    // The other pages of a settings window.
    if let Some(settings) = windows[0].downcast::<SettingsView>() {
        let ids = settings.update(&mut window, |v, _, cx| v.page_ids(cx)).unwrap();
        for id in ids {
            settings.update(&mut window, |v, _, cx| v.select(id, cx)).unwrap();
            window.simulate_resize(size(px(1400.0), px(2400.0)));
            window.run_until_parked();
            assert_named(id, &mut window);
            for (w, h) in [(900.0, 700.0), (300.0, 200.0)] {
                window.simulate_resize(size(px(w), px(h)));
                window.run_until_parked();
                window.update(|window, cx| window.draw(cx).clear(cx));
            }
            for _ in 0..60 {
                window.simulate_keystrokes("tab");
            }
        }
    }
    if closes {
        window.simulate_close();
    }
    if let Some(open) = cx.windows().first() {
        open.update(cx, |_, window, _| window.remove_window()).unwrap();
    }
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "the window closes");
}

/// A new folder with a picture in it, for the windows that show one.
fn picture() -> PathBuf {
    let file = crate::test_support::temp_dir("window-tests-picture").join("picture.png");
    image().save(&file).unwrap();
    file
}

fn image() -> RgbaImage {
    RgbaImage::from_fn(300, 200, |x, y| image::Rgba([x as u8, y as u8, 80, if x < 40 { 90 } else { 255 }]))
}

fn uploaded(response: &str) -> UploadResult {
    UploadResult { url: "https://example.com/a.png".into(), response: response.into(), is_success: true, ..UploadResult::default() }
}

fn task(error: Option<&str>) -> TaskItem {
    let status = if error.is_some() { TaskStatus::Failed } else { TaskStatus::Completed };
    let mut task = TaskItem::new(1, "picture.png".into(), Some(picture()), DataKind::Image, status, None);
    task.error = error.map(str::to_owned);
    task.url = Some("https://example.com/a.png".into());
    task.upload_result = error.is_none().then(|| uploaded("{}"));
    task
}

fn upload() -> crate::before_upload_window::Info {
    crate::before_upload_window::Info { data: crate::before_upload_window::DataType::Image, file_name: "picture.png".into(), image: Some(Arc::new(image())), explicit: None }
}

/// A folder where a file is to be written, which fails.
fn folder_in_the_way(name: &str) -> PathBuf {
    let folder = crate::test_support::temp_dir("window-tests-folder").join(name);
    std::fs::create_dir(&folder).unwrap();
    folder
}

/// The image editor's host says why a picture could not be saved.
fn editor_save_fails(cx: &mut App) {
    let save = crate::jobs::editor_services(&TaskSettings::default()).save.unwrap();
    let done = Box::new(|outcome, _: &mut App| assert_eq!(outcome, sharex_editor::SaveOutcome::Failed));
    save(image(), Some(folder_in_the_way("picture.png")), done, cx);
}

/// Adds two tasks to a history that can't be written: a notification says so, and the second replaces it.
#[cfg(any(windows, target_os = "macos"))]
fn history_write_fails(cx: &mut App) {
    let state = AppState::get_mut(cx);
    state.paths = AppPaths { personal_folder: crate::test_support::temp_dir("window-tests-history").to_path_buf(), portable: false, sandbox: false };
    std::fs::create_dir(state.paths.history_file()).unwrap();
    for _ in 0..2 {
        crate::tasks::add_to_history(&task(None), "Image", "Imgur", &Default::default(), cx);
    }
}

/// A file from a watched folder that can't be moved to the screenshots folder: a notification says so.
#[cfg(any(windows, target_os = "macos"))]
fn watched_file_not_moved(cx: &mut App) {
    let folder = crate::test_support::temp_dir("window-tests-watch");
    crate::watch_folders::move_and_upload(folder.join("gone.png"), folder.join("moved.png"), TaskSettings::default(), cx);
}

/// The main window with tasks of every kind, in the list or as thumbnails.
fn main_window(view: TaskViewMode, cx: &mut App) {
    let state = AppState::get_mut(cx);
    state.config.task_view_mode = view;
    for (id, error) in [(1, None), (2, Some("It failed.")), (3, None)] {
        state.tasks.push(TaskItem { id, ..task(error) });
    }
    state.tasks.push(TaskItem { id: 4, file_name: "ملف".into(), file_path: None, url: None, status: TaskStatus::Working, upload_result: None, ..task(None) });
    crate::main_window::open(cx).unwrap();
}

/// A test for each window: its name and what shows it.
macro_rules! windows {
    (closes: $closes:literal; $($name:ident: $show:expr;)*) => {
        $(#[gpui::test]
        fn $name(cx: &mut TestAppContext) {
            check($show, $closes, cx);
        })*
    };
}

// Windows that read nothing of the computer and start nothing by being opened, and don't maximize, which GPUI's test
// window can't.
windows! {
    closes: true;
    about: crate::about_window::show;
    animated_gif_maker: crate::animated_gif_maker_window::show;
    animated_gif_trimmer: |cx| crate::animated_gif_trimmer_window::show(None, TaskSettings::default(), cx);
    application_settings: crate::app_settings::open;
    auto_capture: |cx| crate::auto_capture_window::show(TaskSettings::default(), cx);
    background_remover: |cx| crate::background_remover_window::show(&TaskSettings::default(), cx);
    color_picker: |cx| crate::color_picker_window::show(&TaskSettings::default(), cx);
    custom_uploader_settings: crate::custom_uploader_settings::open;
    debug_log: crate::debug_log_window::show;
    destination_settings: crate::destination_settings::open;
    directory_indexer: crate::directory_indexer_window::show;
    display_diagnostics: crate::display_diagnostics_window::show;
    crash: |cx| crate::error_window::show_crash("details\nof a crash".into(), None, cx);
    hash_checker: |cx| crate::hash_checker_window::show(None, &TaskSettings::default(), cx);
    hotkey_settings: crate::hotkey_settings::open;
    icon_converter: crate::icon_converter_window::show;
    image_combiner: |cx| crate::image_combiner_window::show(Vec::new(), TaskSettings::default(), cx);
    image_comparer: crate::image_comparer_window::show;
    image_converter: |cx| crate::image_converter_window::show(Vec::new(), cx);
    image_effects: |cx| crate::image_effects_window::show_presets(None, cx);
    image_resizer: |cx| crate::image_resizer_window::show(Vec::new(), cx);
    image_splitter: crate::image_splitter_window::show;
    image_thumbnailer: crate::image_thumbnailer_window::show;
    image_watermark: crate::image_watermark_window::show;
    metadata: |cx| crate::metadata_window::show(None, cx);
    mouse_highlighter_settings: crate::mouse_highlighter_settings::show;
    pin_to_screen: |cx| crate::pin_to_screen::show_startup(TaskSettings::default(), cx);
    qr_code: |cx| crate::qr_code_window::show(crate::qr_code_window::Start::Text(String::new()), cx);
    quick_task_menu_editor: crate::quick_task_menu_editor::open;
    task_settings: crate::task_settings::open_default;
    video_converter: |cx| crate::video_converter_window::show(None, TaskSettings::default(), cx);
    // With something to show.
    after_capture: |cx| crate::after_capture_window::show(Arc::new(image()), Default::default(), TaskSettings::default(), |_, _, _, _| {}, cx);
    after_capture_file: |cx| crate::after_capture_window::show_file(picture(), TaskSettings::default(), |_, _| {}, cx);
    before_upload: |cx| drop(crate::before_upload_window::ask(upload(), TaskSettings::default(), cx));
    after_upload: |cx| crate::after_upload_window::show(task(None), Some(1200), false, cx);
    editor_save_error: editor_save_fails;
    file_exists: |cx| drop(crate::file_exist_window::ask(picture(), cx));
    hash_checker_file: |cx| crate::hash_checker_window::show(Some(picture()), &TaskSettings::default(), cx);
    image_combiner_files: |cx| crate::image_combiner_window::show(vec![picture(), picture()], TaskSettings::default(), cx);
    image_converter_files: |cx| crate::image_converter_window::show(vec![picture(), picture()], cx);
    image_resizer_files: |cx| crate::image_resizer_window::show(vec![picture()], cx);
    large_file: |cx| drop(crate::upload_confirmation_window::ask(crate::upload_confirmation_window::Kind::LargeFile, cx));
    many_files: |cx| drop(crate::upload_confirmation_window::ask(crate::upload_confirmation_window::Kind::MultiUpload(12), cx));
    metadata_file: |cx| crate::metadata_window::show(Some(picture()), cx);
    qr_code_text: |cx| crate::qr_code_window::show(crate::qr_code_window::Start::Text("https://example.com".into()), cx);
    response_json: |cx| crate::response_window::show(uploaded("{\"a\": [1, {\"b\": null}]}"), cx);
    response_xml: |cx| crate::response_window::show(uploaded("<a><b c='1'>text</b></a>"), cx);
    task_error: |cx| crate::error_window::show_task_errors(&task(Some("It failed.\nTwice.")), cx);
    video_thumbnailer: |cx| crate::video_thumbnailer_window::show(TaskSettings::default(), cx);
}

// Closing these ends ShareX or finishes its first start, so they are only opened and drawn.
// Elsewhere a notification can be the desktop's own, which is no window here.
#[cfg(any(windows, target_os = "macos"))]
windows! {
    closes: true;
    history_notification: history_write_fails;
    watch_folder_notification: watched_file_not_moved;
}

windows! {
    closes: false;
    main_empty: |cx| crate::main_window::open(cx).unwrap();
    main_list: |cx| main_window(TaskViewMode::ListView, cx);
    main_thumbnails: |cx| main_window(TaskViewMode::ThumbnailView, cx);
    start_screen: |cx| crate::start_screen::show(|_| {}, cx);
}
