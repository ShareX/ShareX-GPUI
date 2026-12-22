//! Floating drag-and-drop upload target (`ShareX/Presentation/DragDropUpload/DragDropUploadWindow.axaml`):
//! borderless topmost accent tile positioned by `DropAlignment`/`DropOffset`, resizable via `DropSize`,
//! draggable with left-click, dismissible with right-click, uploading dropped files and folders via
//! `upload_jobs::upload_files`.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::{
    div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, ExternalPaths,
    FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowDecorations, WindowHandle, WindowKind,
};
use sharex_core::settings::{ApplicationConfig, TaskSettings};
use sharex_core::ContentAlignment;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::path::{Path, PathBuf};

/// Resolved configuration for the drag-and-drop upload window (`DragDropUploadWindow` constructor).
#[derive(Clone, Debug, PartialEq)]
pub struct DropWindowConfig {
    pub size: f32,
    pub offset: f32,
    pub alignment: ContentAlignment,
    pub normal_opacity: f32,
    pub hover_opacity: f32,
}

impl DropWindowConfig {
    pub fn from_app_config(config: &ApplicationConfig) -> Self {
        let size = config.other_i64("DropSize", 150).clamp(10, 300) as f32;
        let offset = config.other_i64("DropOffset", 5).max(0) as f32;
        let alignment = ContentAlignment::from_name(&config.other_str("DropAlignment"))
            .unwrap_or(ContentAlignment::BottomRight);
        let normal_opacity = config.other_i64("DropOpacity", 100).clamp(1, 255) as f32 / 255.0;
        let hover_opacity = config.other_i64("DropHoverOpacity", 255).clamp(1, 255) as f32 / 255.0;
        Self { size, offset, alignment, normal_opacity, hover_opacity }
    }

    pub fn show_icon(&self) -> bool {
        self.size >= 35.0
    }

    pub fn icon_size(&self) -> f32 {
        (self.size / 3.0).clamp(16.0, 42.0)
    }

    pub fn show_text(&self) -> bool {
        self.size >= 55.0
    }

    pub fn text_size(&self) -> f32 {
        (self.size / 7.0).clamp(10.0, 20.0)
    }
}

/// Computes the top-left `(x, y)` origin for a square `window_size` drop target inside
/// `area = (x, y, width, height)` with `offset` (`DragDropUploadWindow.PositionWindow`).
pub fn compute_window_origin(
    alignment: ContentAlignment,
    area_x: f32,
    area_y: f32,
    area_w: f32,
    area_h: f32,
    window_size: f32,
    offset: f32,
) -> (f32, f32) {
    let x = match alignment {
        ContentAlignment::TopLeft | ContentAlignment::MiddleLeft | ContentAlignment::BottomLeft => area_x + offset,
        ContentAlignment::TopCenter | ContentAlignment::MiddleCenter | ContentAlignment::BottomCenter => {
            area_x + (area_w - window_size) / 2.0
        }
        ContentAlignment::TopRight | ContentAlignment::MiddleRight | ContentAlignment::BottomRight => {
            area_x + area_w - window_size - offset
        }
    };
    let y = match alignment {
        ContentAlignment::TopLeft | ContentAlignment::TopCenter | ContentAlignment::TopRight => area_y + offset,
        ContentAlignment::MiddleLeft | ContentAlignment::MiddleCenter | ContentAlignment::MiddleRight => {
            area_y + (area_h - window_size) / 2.0
        }
        ContentAlignment::BottomLeft | ContentAlignment::BottomCenter | ContentAlignment::BottomRight => {
            area_y + area_h - window_size - offset
        }
    };
    (x, y)
}

#[derive(Default)]
struct OpenDragDropWindow(Option<WindowHandle<DragDropUploadWindow>>);
impl Global for OpenDragDropWindow {}

pub struct DragDropUploadWindow {
    cfg: DropWindowConfig,
    task: Option<TaskSettings>,
    hovered: bool,
    drag_over: bool,
    focus: FocusHandle,
}

/// Opens the singleton Drag and drop upload window, or updates its task settings and activates it
/// (`DragDropUploadWindowIntegration.Show`).
pub fn show(task: Option<TaskSettings>, cx: &mut App) {
    cx.default_global::<OpenDragDropWindow>();
    if let Some(handle) = cx.global::<OpenDragDropWindow>().0 {
        let updated = handle.update(cx, |view, window, cx| {
            view.task = task.clone();
            window.activate_window();
            cx.notify();
        });
        if updated.is_ok() {
            return;
        }
    }
    // A request while the window is opening gives it its task once it is open.
    let latest = task.clone();
    let Some(opening) = sharex_ui::single_window::begin_with("drag and drop upload", cx, move |handle: &WindowHandle<DragDropUploadWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| {
            view.task = latest;
            window.activate_window();
            cx.notify();
        });
    }) else {
        return;
    };

    let cfg = DropWindowConfig::from_app_config(&AppState::get(cx).config);
    // `PositionWindow`: within the primary screen's working area, so the taskbar never covers it. GPUI's visible bounds
    // are that on Windows and macOS; on X11 they are the whole screen, so the desktop's work area is cut to the monitor.
    let area = crate::platform::primary_logical_work_area()
        .or_else(|| cx.primary_display().map(|d| d.visible_bounds()))
        .unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0))));
    let (ox, oy) = compute_window_origin(
        cfg.alignment,
        f32::from(area.origin.x),
        f32::from(area.origin.y),
        f32::from(area.size.width),
        f32::from(area.size.height),
        cfg.size,
        cfg.offset,
    );
    let bounds = Bounds::new(point(px(ox), px(oy)), size(px(cfg.size), px(cfg.size)));
    let title = SharedString::from(tr(m::DragDropUploadWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        is_minimizable: false,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };

    let opened = cx.open_window(options, move |window, cx| {
        // Kept as the window opens, so that a second request finds it open.
        cx.global_mut::<OpenDragDropWindow>().0 = window.window_handle().downcast();
        window.set_window_title(&title);
        crate::platform::set_topmost(window, true);
        // A plain topmost popup at the tile's place, without Windows 11's grey border, rounded corners and shadow,
        // which the borderless C# window doesn't have (`SystemDecorations="None"`).
        let scale = window.scale_factor();
        let device = |v: f32| (v * scale).round() as i32;
        crate::platform::make_menu_popup(window, false, Some((device(ox), device(oy), device(cfg.size), device(cfg.size))), cx);
        window.on_window_should_close(cx, |_, cx| {
            cx.global_mut::<OpenDragDropWindow>().0 = None;
            true
        });
        cx.new(|cx| DragDropUploadWindow {
            cfg,
            task,
            hovered: false,
            drag_over: false,
            focus: cx.focus_handle(),
        })
    });

    opening.detached(opened, "drag and drop upload window", cx);
}

impl Render for DragDropUploadWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        // `PointerExited`: GPUI sends no mouse event when the pointer leaves the window, so the window's own hover flag
        // (which redraws it as it changes) ends the hover look.
        let active = (self.hovered && !sharex_ui::pointer_left_window(window)) || self.drag_over;
        let opacity = if active { self.cfg.hover_opacity } else { self.cfg.normal_opacity };
        let border_px = if self.drag_over { 3.0 } else { 2.0 };

        div()
            .id("drag-drop-upload-window")
            .window_control_area(WindowControlArea::Drag)
            .track_focus(&self.focus)
            .size_full()
            .opacity(opacity)
            .rounded(px(10.0))
            .bg(accent_gradient(&p))
            .scaled_border(border_px)
            .border_color(hsla(p.accent_foreground))
            // `Cursor="SizeAll"`.
            .cursor(sharex_ui::cursor::size_all())
            .text_font(theme.font_family)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .p(px(6.0))
            .when(self.cfg.show_icon(), |d| d.child(icon(i::UPLOAD, self.cfg.icon_size(), p.accent_foreground)))
            .when(self.cfg.show_text(), |d| {
                d.child(
                    div()
                        .text_size(px(self.cfg.text_size()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(p.accent_foreground))
                        .text_center()
                        .child(sharex_ui::line_text::wrapping(SharedString::from(tr(m::DragDropUploadWindow_DropHere)))),
                )
            })
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.hovered != *hovered {
                    this.hovered = *hovered;
                    if !*hovered {
                        this.drag_over = false;
                    }
                    cx.notify();
                }
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(|this, _, _, cx| {
                if !this.drag_over {
                    this.drag_over = true;
                    cx.notify();
                }
            }))
            // A file drag leaving the window gives no hover change (GPUI holds the hover state during a drag).
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                if std::mem::take(&mut this.drag_over) {
                    cx.notify();
                }
            }))
            // `BeginMoveDrag`: on Windows the drag area alone moves the window (GPUI's `start_window_move` does
            // nothing there).
            .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::begin_move_drag(window))
            .on_mouse_down(MouseButton::Right, |_, window, _| {
                window.remove_window();
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.drag_over = false;
                let files: Vec<_> = paths.paths().to_vec();
                if !files.is_empty() {
                    let task = this.task.clone();
                    // After the drop event: the upload may open a confirmation window, which GPUI cannot do while it is
                    // dispatching this window's event.
                    cx.defer(move |cx| {
                        let task = task.unwrap_or_else(|| AppState::get(cx).default_task_settings());
                        crate::upload_jobs::upload_files(files, task, cx);
                    });
                }
                cx.notify();
            }))
    }
}

/// The first dropped path that is a file (`TryGetFiles()?.OfType<IStorageFile>().FirstOrDefault()`).
pub fn dropped_file(paths: &[PathBuf]) -> Option<&Path> {
    paths.iter().find(|p| p.is_file()).map(PathBuf::as_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use serde_json::Value;

    #[test]
    fn config_defaults_and_clamping_match_legacy() {
        let def = DropWindowConfig::from_app_config(&ApplicationConfig::default());
        assert_eq!(def.size, 150.0);
        assert_eq!(def.offset, 5.0);
        assert_eq!(def.alignment, ContentAlignment::BottomRight);
        assert!((def.normal_opacity - 100.0 / 255.0).abs() < 1e-6);
        assert!((def.hover_opacity - 1.0).abs() < 1e-6);
        assert!(def.show_icon());
        assert!(def.show_text());
        assert!((def.icon_size() - 42.0).abs() < 1e-6); // 150 / 3 = 50 clamped to 42
        assert!((def.text_size() - 20.0).abs() < 1e-6); // 150 / 7 = 21.4 clamped to 20

        let mut cfg = ApplicationConfig::default();
        cfg.set_other("DropSize", Value::from(40));
        cfg.set_other("DropOffset", Value::from(-10));
        cfg.set_other("DropAlignment", Value::from("TopLeft"));
        cfg.set_other("DropOpacity", Value::from(0));
        cfg.set_other("DropHoverOpacity", Value::from(999));
        let custom = DropWindowConfig::from_app_config(&cfg);
        assert_eq!(custom.size, 40.0);
        assert_eq!(custom.offset, 0.0);
        assert_eq!(custom.alignment, ContentAlignment::TopLeft);
        assert!((custom.normal_opacity - 1.0 / 255.0).abs() < 1e-6);
        assert!((custom.hover_opacity - 1.0).abs() < 1e-6);
        assert!(custom.show_icon());
        assert!(!custom.show_text()); // hidden below 55px
        assert_eq!(custom.icon_size(), 16.0); // 40 / 3 = 13.3 clamped to 16
    }

    #[test]
    fn compute_window_origin_places_all_nine_alignments() {
        let (ax, ay, aw, ah, sz, off) = (100.0, 50.0, 1000.0, 600.0, 150.0, 10.0);
        assert_eq!(compute_window_origin(ContentAlignment::TopLeft, ax, ay, aw, ah, sz, off), (110.0, 60.0));
        assert_eq!(compute_window_origin(ContentAlignment::TopCenter, ax, ay, aw, ah, sz, off), (525.0, 60.0));
        assert_eq!(compute_window_origin(ContentAlignment::TopRight, ax, ay, aw, ah, sz, off), (940.0, 60.0));
        assert_eq!(compute_window_origin(ContentAlignment::MiddleLeft, ax, ay, aw, ah, sz, off), (110.0, 275.0));
        assert_eq!(compute_window_origin(ContentAlignment::MiddleCenter, ax, ay, aw, ah, sz, off), (525.0, 275.0));
        assert_eq!(compute_window_origin(ContentAlignment::MiddleRight, ax, ay, aw, ah, sz, off), (940.0, 275.0));
        assert_eq!(compute_window_origin(ContentAlignment::BottomLeft, ax, ay, aw, ah, sz, off), (110.0, 490.0));
        assert_eq!(compute_window_origin(ContentAlignment::BottomCenter, ax, ay, aw, ah, sz, off), (525.0, 490.0));
        assert_eq!(compute_window_origin(ContentAlignment::BottomRight, ax, ay, aw, ah, sz, off), (940.0, 490.0));
    }

    #[test]
    fn the_first_dropped_file_is_used() {
        let dir = temp_dir("drop");
        let file = dir.join("b.png");
        std::fs::write(&file, b"x").unwrap();
        let paths = vec![dir.clone(), dir.join("missing.png"), file.clone()];
        assert_eq!(dropped_file(&paths), Some(file.as_path()));
        assert_eq!(dropped_file(std::slice::from_ref(&dir)), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
