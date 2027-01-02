//! The ShareX Image Editor (`ShareX.ImageEditor`): the editor view, its window, and the annotation toolbar that
//! Region Capture shares.

pub mod surface;
pub mod toolbar;
pub mod toolbar_items;
pub mod tools;
pub mod view;
mod overlays;
pub mod cursors;
mod drawn_cursors;
pub mod font_picker;
pub mod annotation_canvas;
pub mod annotation_layers;
pub mod background_panel;
mod compact_toolbar;
mod effect_search;
mod effects_panel;
pub mod file_menu;
pub mod start_screen;
pub mod text_box;
pub mod toolbar_customize;
pub mod toolbar_customize_dialog;
pub mod canvas_size;
mod canvas_pan;
mod scroll_bars;
pub mod shortcuts;
mod transition;
pub mod emoji;
pub mod emoji_picker;
pub mod top_toolbar;
pub mod window_state;

pub use view::{CaptureRequest, EditorConfig, EditorView, HostServices, ImageAction, OptionsCallback, SaveAsRequest, SaveDone, SaveOutcome, SaveRequest};

use gpui::{px, size, App, AppContext, Bounds, Focusable, TitlebarOptions, WindowBounds, WindowOptions};
use sharex_annotate::EditorOptions;
use sharex_ui::window_place::TargetScreen;
use std::path::PathBuf;

/// The image the editor holds when it opens without one, under the start screen: 800 x 600 in the editor's background
/// color (`Background.Main`) in the current theme, so it does not show, as ShareX shows no image there.
pub fn blank_image(cx: &App) -> image::RgbaImage {
    let c = sharex_ui::Theme::get(cx).palette.background_main;
    image::RgbaImage::from_pixel(800, 600, image::Rgba([c.r, c.g, c.b, 255]))
}

/// The window options the editor opens with ([`window_state::open_state`]): maximized (`WindowState="Maximized"`) or
/// at the remembered size, position and state (`ApplySavedWindowState`), on `screen`
/// (`DesktopServices.PlaceOnMainWindowScreen`: the main window's screen while it is shown, else the pointer's) unless
/// the remembered position is on it, with the restore bounds centred there as `CenterScreen` centres them. On Windows
/// and macOS the window opens on the screen's display (GPUI on Windows keeps the bounds only when they are on that
/// display, which is the primary without one); on X11 the window is placed on the screen's monitor, or at the
/// remembered frame position, and maximized there before it is mapped (#1248). Wayland doesn't let a window place
/// itself, so only the size and the maximized state apply there. Without a screen, the primary display.
fn editor_window_options(options: &EditorOptions, screen: Option<TargetScreen>, cx: &App) -> (WindowOptions, window_state::OpenState) {
    // The screens in the unit the position is remembered in (desktop pixels on Windows and X11).
    let screens = sharex_ui::window_place::frame_placement_screens(cx);
    let rects: Vec<_> = screens.iter().map(|s| s.bounds).collect();
    let target = screen.and_then(|t| screens.iter().position(|s| s.target.is(t)));
    let state = window_state::open_state(options, &rects, target);
    // The screen the window opens on: the target, the remembered position's, or the one given when it isn't listed.
    let screen = state.screen.map(|i| screens[i].target).or(screen);
    let display_id = screen.and_then(|s| s.display);
    let restored = size(px(state.size.0), px(state.size.1));
    let bounds = match (state.position, screen) {
        // `WindowStartupLocation.Manual` at the remembered position: put there before the map on X11.
        (Some(position), _) => sharex_ui::window_place::opens_at_saved_frame_position(position, display_id, restored, cx),
        (None, Some(target)) => sharex_ui::window_place::centered_on_screen(target, restored, cx),
        (None, None) => sharex_ui::window_place::centered(None, restored, cx),
    };
    let window_bounds = if state.maximized { sharex_ui::window_place::maximized(bounds) } else { WindowBounds::Windowed(bounds) };
    let window_options = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions { title: None, appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(window_state::MIN_SIZE.0), px(window_state::MIN_SIZE.1))),
        display_id,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    (window_options, state)
}

/// Focuses a window's `view`, which takes the focus back when the box or picker that had it closes, so its shortcuts
/// still work.
fn take_focus<V: Focusable>(view: &gpui::Entity<V>, window: &mut gpui::Window, cx: &mut App) {
    let handle = view.focus_handle(cx);
    window.focus(&handle, cx);
    view.update(cx, |_, cx| sharex_ui::focus::keep_focus(&handle, window, cx));
}

/// Opens an editor window on `image`: `setup` finishes the view before its first frame, and `closed` runs when the window
/// is closed by the user, once nothing keeps it open.
fn open_editor(
    image: image::RgbaImage,
    options: EditorOptions,
    config: EditorConfig,
    screen: Option<TargetScreen>,
    cx: &mut App,
    setup: impl FnOnce(&mut EditorView, &mut gpui::Context<EditorView>) + 'static,
    closed: impl Fn(&gpui::Entity<EditorView>, &mut App) + 'static,
) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let (window_options, state) = editor_window_options(&options, screen, cx);
    let opening = gpui::open_window(window_options, cx, move |window, cx| {
        let view = cx.new(|cx| {
            let mut v = EditorView::new(image, options, config, cx);
            setup(&mut v, cx);
            if v.config.open_background_panel {
                v.toggle_background_panel(cx);
            }
            v
        });
        window.set_window_title(&view.read(cx).title());
        EditorView::watch_window_state(&view, state.maximized, window, cx);
        take_focus(&view, window, cx);
        // Closing with unsaved changes asks first (`RequestClose`).
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let close = v.update(cx, |v, cx| v.should_close(window, cx));
            if close {
                closed(&v, cx);
            }
            close
        });
        view
    });
    cx.spawn(async move |_| opening.await.map(|(window, _)| window))
}

/// Hands back the options of every open editor, for when ShareX closes without closing them one by one.
pub fn save_open_options(cx: &mut App) {
    for window in cx.windows() {
        if let Some(editor) = window.downcast::<EditorView>() {
            let _ = editor.update(cx, |v, window, cx| v.hand_back_options(window, cx));
        }
    }
}

/// Opens the editor on `image` in its own window; the task gives the window once it is open (`sharex_ui::when_open`).
pub fn open_editor_window(
    image: image::RgbaImage,
    path: Option<PathBuf>,
    options: EditorOptions,
    config: EditorConfig,
    screen: Option<TargetScreen>,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let setup = move |v: &mut EditorView, cx: &mut gpui::Context<EditorView>| {
        if let Some(p) = &path {
            v.remember_recent(p);
        }
        v.file_path = path;
        if v.config.show_start_screen {
            v.open_start_screen(cx);
        }
    };
    open_editor(image, options, config, screen, cx, setup, |_, _| {})
}

/// Opens the editor for an after capture task (`TaskHelpers.AnnotateImage`): Continue or Enter calls `done` with
/// the edited image, Cancel, Escape or closing the window with `None`.
///
/// The window opens asynchronously; the task gives it once it is open (`sharex_ui::when_open`).
pub fn open_editor_task(
    image: image::RgbaImage,
    options: EditorOptions,
    config: EditorConfig,
    screen: Option<TargetScreen>,
    cx: &mut App,
    done: impl FnOnce(Option<image::RgbaImage>, &mut App) + 'static,
) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let cancel = |v: &gpui::Entity<EditorView>, cx: &mut App| {
        if let Some(done) = v.update(cx, |v, _| v.task.take()) {
            cx.defer(move |cx| done(None, cx));
        }
    };
    open_editor(image, options, config, screen, cx, move |v, _| v.task = Some(Box::new(done)), cancel)
}

/// Opens the toolbar customization dialog in its own window (`ShowToolbarEditor` of the task settings): `layout` is
/// the toolbar to edit, `defaults` what Reset goes back to; `on_save` gets the new `ToolbarItems` when OK is pressed.
pub fn open_toolbar_customization(
    layout: toolbar_items::ToolbarLayout,
    defaults: toolbar_items::ToolbarLayout,
    on_save: impl Fn(Vec<sharex_annotate::ToolbarItemOptions>, &mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    use toolbar_customize_dialog::{CancelCallback, SaveCallback, ToolbarCustomizationDialog};
    let bounds = Bounds::centered(None, size(px(722.0), px(642.0)), cx);
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(sharex_l10n::tr(sharex_l10n::image_editor::ToolbarCustomizationDialogView_CustomizeToolbar).to_string().into()), appears_transparent: false, traffic_light_position: None }),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let on_save = std::rc::Rc::new(on_save);
    let opening = gpui::open_window(window_options, cx, move |window, cx| {
        let save: SaveCallback = std::rc::Rc::new(move |items, window, cx| {
            on_save(items, cx);
            window.remove_window();
        });
        let cancel: CancelCallback = std::rc::Rc::new(|window, _| window.remove_window());
        let view = cx.new(|cx| ToolbarCustomizationDialog::new(&layout, &defaults, save, cancel, cx));
        take_focus(&view, window, cx);
        view
    });
    cx.spawn(async move |_| opening.await.map(|(window, _)| window))
}
