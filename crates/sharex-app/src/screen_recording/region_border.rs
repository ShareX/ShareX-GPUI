//! 1px dashed recording region outline (`RecordingRegionBorder.cs`) and standalone setup preview window.

use gpui::{
    canvas, div, fill, point, px, size, App, AppContext, Bounds, Context, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use sharex_record::PixelRect;
use sharex_theme::Rgba8;
use sharex_ui::hsla;

/// Width in physical pixels of the dashed border drawn around the capture region.
pub const BORDER_PIXELS: i32 = 1;

/// Dash and gap length (px) matching `new DashStyle([5, 5], 0)` and `new DashStyle([5, 5], 5)`.
pub const DASH_LENGTH: f32 = 5.0;

/// Semi-opaque dark backdrop behind the accent dashes (`Color.FromArgb(220, 20, 20, 20)`).
pub const BACKDROP_COLOR: Rgba8 = Rgba8::argb(0xDC14_1414);

/// Goldenrod accent used while waiting, paused, or configuring (`Brushes.Goldenrod`).
pub const GOLDENROD: Rgba8 = Rgba8::rgb(0xDAA520);

/// Red accent used while actively recording (`Brushes.Red`).
pub const RECORDING_RED: Rgba8 = Rgba8::rgb(0xFF0000);

/// Lime accent of the Scrolling capture region (`ScrollingCaptureRegionWindow`, `AccentBrush="Lime"`).
pub const LIME: Rgba8 = Rgba8::rgb(0x00FF00);

/// Which accent color the region border and status dot display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderAccent {
    #[default]
    Waiting,
    Recording,
    /// Scrolling capture's region while it captures.
    Scrolling,
}

impl BorderAccent {
    pub const fn color(self) -> Rgba8 {
        match self {
            Self::Waiting => GOLDENROD,
            Self::Recording => RECORDING_RED,
            Self::Scrolling => LIME,
        }
    }
}

/// Computes `[start, end]` intervals along a span of `length` pixels for a repeating dash pattern
/// `(dash, gap)` starting at `phase` pixels into the cycle.
pub fn dash_segments(length: f32, dash: f32, gap: f32, phase: f32) -> Vec<(f32, f32)> {
    if !length.is_finite() || length <= 0.0 || dash <= 0.0 || gap <= 0.0 {
        return Vec::new();
    }
    let period = dash + gap;
    let mut pos = -(phase.rem_euclid(period));
    let mut out = Vec::new();
    while pos < length {
        let start = pos.max(0.0);
        let end = (pos + dash).min(length);
        if end > start {
            out.push((start, end));
        }
        pos += period;
    }
    out
}

/// Paints a 1px alternating two-color dashed rectangle around `bounds`, matching `RecordingRegionBorder.Render`.
pub fn paint_dashed_rect(bounds: Bounds<Pixels>, accent: Rgba8, window: &mut Window) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let stroke = (1.0 / window.scale_factor().max(1.0)).max(0.5);
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let x1 = x0 + w - stroke;
    let y1 = y0 + h - stroke;

    let passes = [(BACKDROP_COLOR, 0.0), (accent, DASH_LENGTH)];
    for (color, phase) in passes {
        let paint_color = hsla(color);
        for (a, b) in dash_segments(w, DASH_LENGTH, DASH_LENGTH, phase) {
            let top = Bounds::new(point(px(x0 + a), px(y0)), size(px(b - a), px(stroke)));
            window.paint_quad(fill(top, paint_color));
            let bottom = Bounds::new(point(px(x0 + a), px(y1)), size(px(b - a), px(stroke)));
            window.paint_quad(fill(bottom, paint_color));
        }
        for (a, b) in dash_segments(h, DASH_LENGTH, DASH_LENGTH, phase) {
            let left = Bounds::new(point(px(x0), px(y0 + a)), size(px(stroke), px(b - a)));
            window.paint_quad(fill(left, paint_color));
            let right = Bounds::new(point(px(x1), px(y0 + a)), size(px(stroke), px(b - a)));
            window.paint_quad(fill(right, paint_color));
        }
    }
}

/// Reusable GPUI element for the 1px dashed recording border.
pub struct RecordingRegionBorder {
    accent: BorderAccent,
}

impl RecordingRegionBorder {
    pub const fn new(accent: BorderAccent) -> Self {
        Self { accent }
    }

    pub fn into_element(self) -> impl IntoElement {
        let accent = self.accent.color();
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                paint_dashed_rect(bounds, accent, window);
            },
        )
        .size_full()
    }
}

/// Matched monitor geometry and GPUI display ID for a screen recording overlay.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayerMonitor {
    pub bounds: PixelRect,
    pub logical: (f32, f32, f32, f32),
    pub scale: f32,
    pub display_id: Option<gpui::DisplayId>,
}

/// Finds the monitor and matching GPUI display for `region`.
pub(crate) fn match_layer_monitor(region: PixelRect, cx: &App) -> Option<LayerMonitor> {
    let monitors = sharex_capture::monitors().ok()?;
    if monitors.is_empty() {
        return None;
    }
    let center = (
        region.x + region.width as i32 / 2,
        region.y + region.height as i32 / 2,
    );
    let idx = monitors
        .iter()
        .position(|m| m.bounds.contains(center.0, center.1))
        .or_else(|| monitors.iter().position(|m| m.primary))
        .unwrap_or(0);
    let mon = &monitors[idx];
    let displays = cx.displays();
    let matched = sharex_region::overlay::match_monitors(&monitors, &displays);
    let display_id = matched
        .get(idx)
        .and_then(|d| *d)
        .map(|di| displays[di].id());
    Some(LayerMonitor {
        bounds: PixelRect::new(mon.bounds.x, mon.bounds.y, mon.bounds.width, mon.bounds.height),
        logical: mon.logical,
        scale: mon.pixels_per_point().max(0.5),
        display_id,
    })
}

/// Resolves the work area and desktop-pixels-per-point scale from an enumerated monitor list
/// and optional desktop work-area overrides for `point` (in desktop pixels).
pub(crate) fn desktop_screen_from_monitors(
    monitors: &[sharex_capture::MonitorInfo],
    work_areas: &[(crate::sys::DesktopRect, crate::sys::DesktopRect)],
    point: (i32, i32),
) -> Option<(crate::actions_toolbar::Rect, f32)> {
    let mon = monitors
        .iter()
        .find(|m| m.bounds.contains(point.0, point.1))
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())?;
    let bounds = (
        mon.bounds.x,
        mon.bounds.y,
        mon.bounds.width as i32,
        mon.bounds.height as i32,
    );
    let work = work_areas
        .iter()
        .find(|(b, _)| *b == bounds)
        .map_or_else(
            || crate::actions_toolbar::Rect::new(bounds.0, bounds.1, bounds.2, bounds.3),
            |(_, w)| crate::actions_toolbar::Rect::new(w.0, w.1, w.2, w.3),
        );
    Some((work, mon.pixels_per_point().max(0.5)))
}

/// Returns the monitor work area and desktop-pixels-per-point scale at `point`.
///
/// Matches [`crate::actions_toolbar::placement`], including on mixed-scale macOS and Wayland
/// desktops where all monitors share the largest output scale's pixel grid.
pub(crate) fn desktop_screen_at(point: (i32, i32)) -> Option<(crate::actions_toolbar::Rect, f32)> {
    let work_areas = crate::sys::monitor_work_areas();
    let monitors = sharex_region::overlay::gpui_monitors().ok()?;
    desktop_screen_from_monitors(&monitors, &work_areas, point)
}

/// The outline window's frame (desktop pixels: x, y, width, height): the region with [`BORDER_PIXELS`] around it, as
/// C# draws it. Where the system places windows on whole points ([`crate::sys::WINDOWS_PLACED_IN_POINTS`]) the frame is
/// widened to whole points instead (see [`outline_frame_in_points`]).
pub fn outline_frame(region: PixelRect, scale: f32) -> (i32, i32, i32, i32) {
    if crate::sys::WINDOWS_PLACED_IN_POINTS {
        outline_frame_in_points(region, scale)
    } else {
        outline_frame_in_pixels(region)
    }
}

/// The region with [`BORDER_PIXELS`] around it.
fn outline_frame_in_pixels(region: PixelRect) -> (i32, i32, i32, i32) {
    let grow = (BORDER_PIXELS * 2) as u32;
    (
        region.x.saturating_sub(BORDER_PIXELS),
        region.y.saturating_sub(BORDER_PIXELS),
        i32::try_from(region.width.saturating_add(grow)).unwrap_or(i32::MAX),
        i32::try_from(region.height.saturating_add(grow)).unwrap_or(i32::MAX),
    )
}

/// The frame at least [`BORDER_PIXELS`] outside `region`, with its edges widened outwards to whole points. At 2x a
/// frame 1px outside starts half a point out, which macOS rounds onto the region, so the outline's top row was in a
/// scrolling capture. At a whole-number scale the edges are whole logical pixels; at a fractional scale they are the
/// nearest desktop pixels at or outside a whole point.
fn outline_frame_in_points(region: PixelRect, scale: f32) -> (i32, i32, i32, i32) {
    let scale = if scale.is_finite() && scale > 0.0 { f64::from(scale) } else { 1.0 };
    let edge = |start: i32, length: u32| {
        let lo = (f64::from(start.saturating_sub(BORDER_PIXELS)) / scale).floor();
        let hi = ((f64::from(start) + f64::from(length) + f64::from(BORDER_PIXELS)) / scale).ceil();
        let px0 = (lo * scale).floor() as i32;
        (px0, ((hi * scale).ceil() as i32).saturating_sub(px0).max(BORDER_PIXELS * 2 + 1))
    };
    let (x, w) = edge(region.x, region.width);
    let (y, h) = edge(region.y, region.height);
    (x, y, w, h)
}

/// Converts a physical desktop `region` (with 1px outer border) into monitor-local logical
/// coordinates clamped within the monitor's logical bounds.
pub fn monitor_local_border_rect(
    region: PixelRect,
    monitor_bounds: PixelRect,
    monitor_logical: (f32, f32),
    scale: f32,
) -> Bounds<Pixels> {
    let scale = scale.max(0.5);
    let mon_w = monitor_bounds.width as i32;
    let mon_h = monitor_bounds.height as i32;
    let left_px = (region.x - BORDER_PIXELS - monitor_bounds.x).clamp(0, (mon_w - 2).max(0));
    let top_px = (region.y - BORDER_PIXELS - monitor_bounds.y).clamp(0, (mon_h - 2).max(0));
    let right_px =
        (region.right() + BORDER_PIXELS - monitor_bounds.x).clamp(left_px + 2, mon_w.max(2));
    let bottom_px =
        (region.bottom() + BORDER_PIXELS - monitor_bounds.y).clamp(top_px + 2, mon_h.max(2));

    let max_w = monitor_logical.0.max(2.0);
    let max_h = monitor_logical.1.max(2.0);
    let x = (left_px as f32 / scale).clamp(0.0, (max_w - 2.0).max(0.0));
    let y = (top_px as f32 / scale).clamp(0.0, (max_h - 2.0).max(0.0));
    let w = ((right_px - left_px) as f32 / scale).clamp(2.0, (max_w - x).max(2.0));
    let h = ((bottom_px - top_px) as f32 / scale).clamp(2.0, (max_h - y).max(2.0));
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Borderless transparent window that draws the region outline behind the pre-recording setup bar
/// (`ScrollingCaptureRegionWindow` in `ScreenRecorderBarWindow.ShowRegion`).
pub struct RegionOutlineWindow {
    accent: BorderAccent,
    overlay_rect: Option<Bounds<Pixels>>,
}

impl RegionOutlineWindow {
    /// Opens a transparent border window 1px outside `region` (in desktop pixels). GPUI opens it asynchronously: the
    /// task gives the window once it is open.
    pub fn open(
        region: PixelRect,
        title: impl Into<SharedString>,
        accent: BorderAccent,
        cx: &mut App,
    ) -> gpui::Task<anyhow::Result<WindowHandle<Self>>> {
        let title = title.into();
        let layer_opening = if crate::sys::layer_record::use_layer_shell()
            && let Some(lm) = match_layer_monitor(region, cx)
            && let Some(kind) =
                crate::sys::layer_record::fullscreen_overlay_kind("sharex-record-border", false)
        {
            let rect = monitor_local_border_rect(
                region,
                lm.bounds,
                (lm.logical.2, lm.logical.3),
                lm.scale,
            );
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(lm.logical.2.max(1.0)), px(lm.logical.3.max(1.0))),
                ))),
                display_id: lm.display_id,
                titlebar: None,
                focus: false,
                show: true,
                kind,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: sharex_ui::window_icon::app_id(),
                ..Default::default()
            };
            let title_layer = title.clone();
            Some(cx.open_window(options, move |window, cx| {
                crate::platform::note_opened_without_focus(window, cx);
                window.set_window_title(&title_layer);
                crate::sys::layer_record::set_input_region(window, Some(&[]));
                cx.new(|_| Self {
                    accent,
                    overlay_rect: Some(rect),
                })
            }))
        } else {
            None
        };
        // The layer surface first where there is one; a compositor that turns it down gets the popup.
        cx.spawn(async move |cx| {
            if let Some(layer_opening) = layer_opening {
                match layer_opening.await {
                    Ok(handle) => return Ok(handle),
                    Err(e) if sharex_region::layer_shell_unsupported(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            cx.update(|cx| Self::open_popup(region, title, accent, cx)).await
        })
    }

    /// The border as a popup window cut to its frame, where there is no layer surface.
    fn open_popup(region: PixelRect, title: SharedString, accent: BorderAccent, cx: &mut App) -> gpui::Task<anyhow::Result<WindowHandle<Self>>> {
        let corner = (region.x.saturating_sub(BORDER_PIXELS), region.y.saturating_sub(BORDER_PIXELS));
        let scale = desktop_screen_at(corner).map_or(1.0, |(_, s)| s);
        let (frame_x, frame_y, frame_w, frame_h) = outline_frame(region, scale);
        let logical_size = size(px(frame_w as f32 / scale), px(frame_h as f32 / scale));
        let (bounds, display_id) =
            crate::actions_toolbar::placement((frame_x, frame_y), logical_size, cx)
                .unwrap_or_else(|| {
                    (
                        Bounds::new(point(px(frame_x as f32), px(frame_y as f32)), logical_size),
                        None,
                    )
                });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: sharex_ui::window_icon::app_id(),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            crate::platform::note_opened_without_focus(window, cx);
            window.set_window_title(&title);
            crate::platform::make_menu_popup(
                window,
                false,
                Some((frame_x, frame_y, frame_w, frame_h)),
                cx,
            );
            // Only the 1px frame is drawn, so the window keeps only it and the pointer goes through to the region
            // under it (`ApplyNativeFrameRegion`, `WS_EX_TRANSPARENT`).
            crate::sys::make_frame_only(
                crate::platform::native_handle(window),
                frame_w,
                frame_h,
                BORDER_PIXELS,
                cx,
            );
            // Nor the keyboard: the keys Scrolling capture sends go to the window under it.
            crate::sys::keep_keyboard_off(window);
            cx.new(|_| Self {
                accent,
                overlay_rect: None,
            })
        })
    }
}

impl Render for RegionOutlineWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        if let Some(rect) = self.overlay_rect {
            div().relative().size_full().child(
                div()
                    .absolute()
                    .left(rect.origin.x)
                    .top(rect.origin.y)
                    .w(rect.size.width)
                    .h(rect.size.height)
                    .child(RecordingRegionBorder::new(self.accent).into_element()),
            )
        } else {
            div()
                .size_full()
                .child(RecordingRegionBorder::new(self.accent).into_element())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_frame_in_points_lies_outside_the_region_on_whole_points() {
        // At 1x it is the region with 1px around it.
        assert_eq!(outline_frame_in_points(PixelRect::new(460, 220, 1261, 781), 1.0), (459, 219, 1263, 783));
        // At 2x a half point out would be rounded onto the region, so it goes a whole point out.
        let (x, y, w, h) = outline_frame_in_points(PixelRect::new(460, 220, 1261, 781), 2.0);
        assert_eq!((x, y, w, h), (458, 218, 1264, 784));
        // The region's right and bottom edges are 1721 and 1001, and the frame ends past them.
        assert!(x <= 459 && y <= 219 && x + w > 1721 && y + h > 1001);
        assert_eq!((x % 2, y % 2, w % 2, h % 2), (0, 0, 0, 0));
        // At fractional scales the edges can land on part points, but the frame never reaches into the region.
        for scale in [1.25, 1.5, 1.75, 2.25, 2.5] {
            for r in [PixelRect::new(100, 101, 50, 51), PixelRect::new(-7, 3, 1, 999), PixelRect::new(461, 219, 1261, 781)] {
                let (x, y, w, h) = outline_frame_in_points(r, scale);
                let (right, bottom) = (r.x + r.width as i32, r.y + r.height as i32);
                assert!(x < r.x && y < r.y && x + w > right && y + h > bottom, "{scale} {x} {y} {w} {h}");
            }
        }
    }

    #[test]
    fn the_outline_frame_in_pixels_is_the_region_with_one_pixel_around_it() {
        // What the outline window used before frames were widened to points, and what C# draws.
        let old = |r: PixelRect| {
            (
                r.x.saturating_sub(BORDER_PIXELS),
                r.y.saturating_sub(BORDER_PIXELS),
                r.width.saturating_add((BORDER_PIXELS * 2) as u32) as i32,
                r.height.saturating_add((BORDER_PIXELS * 2) as u32) as i32,
            )
        };
        for r in [PixelRect::new(460, 220, 1261, 781), PixelRect::new(100, 101, 50, 51), PixelRect::new(-1920, -5, 7, 3)] {
            assert_eq!(outline_frame_in_pixels(r), old(r));
        }
        assert_eq!(outline_frame_in_pixels(PixelRect::new(i32::MIN, 0, u32::MAX, 1)), (i32::MIN, -1, i32::MAX, 3));
        if !crate::sys::WINDOWS_PLACED_IN_POINTS {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                assert_eq!(outline_frame(PixelRect::new(100, 101, 50, 51), scale), (99, 100, 52, 53));
            }
        }
    }

    #[test]
    fn dash_segments_alternate_and_clip_to_length() {
        let phase0 = dash_segments(20.0, 5.0, 5.0, 0.0);
        assert_eq!(phase0, vec![(0.0, 5.0), (10.0, 15.0)]);

        let phase5 = dash_segments(20.0, 5.0, 5.0, 5.0);
        assert_eq!(phase5, vec![(5.0, 10.0), (15.0, 20.0)]);

        let clipped = dash_segments(12.0, 5.0, 5.0, 0.0);
        assert_eq!(clipped, vec![(0.0, 5.0), (10.0, 12.0)]);

        assert!(dash_segments(0.0, 5.0, 5.0, 0.0).is_empty());
        assert!(dash_segments(-10.0, 5.0, 5.0, 0.0).is_empty());
    }

    #[test]
    fn border_accent_colors_match_reference() {
        assert_eq!(BorderAccent::Waiting.color(), GOLDENROD);
        assert_eq!(BorderAccent::Recording.color(), RECORDING_RED);
    }

    #[test]
    fn monitor_local_border_rect_handles_fullscreen_and_secondary_monitors() {
        // Fullscreen 3840x2160 at 1.25x clamps cleanly to monitor's 3072x1728 logical bounds.
        let full = monitor_local_border_rect(
            PixelRect::new(0, 0, 3840, 2160),
            PixelRect::new(0, 0, 3840, 2160),
            (3072.0, 1728.0),
            1.25,
        );
        assert_eq!(
            full,
            Bounds::new(point(px(0.0), px(0.0)), size(px(3072.0), px(1728.0)))
        );

        // Sub-region on primary monitor expands by 1px on each edge.
        let sub = monitor_local_border_rect(
            PixelRect::new(100, 200, 640, 360),
            PixelRect::new(0, 0, 3840, 2160),
            (3072.0, 1728.0),
            1.25,
        );
        assert_eq!(
            sub,
            Bounds::new(
                point(px(99.0 / 1.25), px(199.0 / 1.25)),
                size(px(642.0 / 1.25), px(362.0 / 1.25))
            )
        );

        // Second monitor offset to x=3840 maps into monitor-local coordinates starting at x=0.
        let second = monitor_local_border_rect(
            PixelRect::new(3940, 100, 400, 300),
            PixelRect::new(3840, 0, 1920, 1080),
            (1920.0, 1080.0),
            1.0,
        );
        assert_eq!(
            second,
            Bounds::new(point(px(99.0), px(99.0)), size(px(402.0), px(302.0)))
        );
    }

    #[test]
    fn desktop_screen_uses_shared_desktop_grid_scale_on_mixed_scale_macos() {
        let monitors = [
            sharex_capture::MonitorInfo {
                id: 1,
                name: "Built-in Retina Display".into(),
                primary: true,
                bounds: sharex_capture::PixelRect {
                    x: 0,
                    y: 0,
                    width: 3840,
                    height: 2160,
                },
                scale_factor: 2.0,
                logical: (0.0, 0.0, 1920.0, 1080.0),
            },
            sharex_capture::MonitorInfo {
                id: 2,
                name: "External 1080p".into(),
                primary: false,
                // On macOS, `sharex-capture` scales all monitor bounds by `max_scale` (2.0).
                bounds: sharex_capture::PixelRect {
                    x: 3840,
                    y: 0,
                    width: 3840,
                    height: 2160,
                },
                scale_factor: 1.0,
                logical: (1920.0, 0.0, 1920.0, 1080.0),
            },
        ];

        let (work_primary, scale_primary) =
            desktop_screen_from_monitors(&monitors, &[], (1000, 700)).unwrap();
        assert_eq!(scale_primary, 2.0);
        assert_eq!(
            work_primary,
            crate::actions_toolbar::Rect::new(0, 0, 3840, 2160)
        );

        let (work_secondary, scale_secondary) =
            desktop_screen_from_monitors(&monitors, &[], (4240, 300)).unwrap();
        assert_eq!(scale_secondary, 2.0);
        assert_eq!(
            work_secondary,
            crate::actions_toolbar::Rect::new(3840, 0, 3840, 2160)
        );
    }
}
