//! Opens the app's windows, each in a test of its own, on GPUI's test platform and draws them at several sizes, to
//! catch a window that panics as it opens, is drawn or closes. The state is a sandbox's, which saves nothing and has no
//! updates to look for.

use crate::state::AppState;
use gpui::{point, px, size, App, Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext};
use sharex_core::settings::TaskSettings;
use sharex_core::AppPaths;
use sharex_ui::settings::SettingsView;

fn check(show: fn(&mut App), cx: &mut TestAppContext) {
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
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);
    let mut window = VisualTestContext::from_window(windows[0], cx);
    for (w, h) in [(900.0, 700.0), (200.0, 120.0), (2600.0, 1500.0)] {
        window.simulate_resize(size(px(w), px(h)));
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        // Over everything, with the wheel turned, but nothing is clicked: that could start something.
        for (x, y) in (0..12).flat_map(|x| (0..8).map(move |y| (x, y))) {
            let at = point(px(w * (x as f32 + 0.5) / 12.0), px(h * (y as f32 + 0.5) / 8.0));
            window.simulate_mouse_move(at, None, Modifiers::none());
            let delta = ScrollDelta::Lines(point(0.0, if x % 2 == 0 { -3.0 } else { 3.0 }));
            window.simulate_event(ScrollWheelEvent { position: at, delta, ..Default::default() });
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
    window.simulate_close();
    if let Some(open) = cx.windows().first() {
        open.update(cx, |_, window, _| window.remove_window()).unwrap();
    }
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "the window closes");
}

/// A test for each window: its name and what shows it.
macro_rules! windows {
    ($($name:ident: $show:expr;)*) => {
        $(#[gpui::test]
        fn $name(cx: &mut TestAppContext) {
            check($show, cx);
        })*
    };
}

// Windows that read nothing of the computer and start nothing by being opened, and don't maximize, which GPUI's test
// window can't.
windows! {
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
    video_thumbnailer: |cx| crate::video_thumbnailer_window::show(TaskSettings::default(), cx);
}
