//! Windows that size to their content (`SizeToContent="Height"`, `CanResize="False"`): the start screen, the icon pack
//! question and the message box measure their content after layout and fit the window to it.

use crate::native::{resize_window, resize_window_about_center, set_window_rect, window_rect};
use gpui::{div, px, size, App, IntoElement, Pixels, Styled, Window};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Where a window that sizes to its content goes the first time it knows its height.
#[derive(Clone, Copy)]
pub enum Placement {
    /// `CenterScreen`: centred on the work area of its display, and no taller than it (`FitToWorkingArea`): on a
    /// short screen the window is capped to the work area and its content scrolls.
    CenterScreen,
    /// `CenterOwner`: centred over this window rectangle (desktop pixels; on macOS GPUI's points,
    /// [`crate::native::owner_rect`]).
    CenterOwner(Option<(i32, i32, i32, i32)>),
}

/// Whether the compositor or window manager currently dictates the window's size (maximized, fullscreen, or tiled).
/// Programmatically shrinking such a window on Wayland shrinks its surface buffer inside a larger compositor tile.
pub fn is_compositor_sized(window: &Window) -> bool {
    if window.is_maximized()
        || window.is_fullscreen()
        || matches!(window.window_decorations(), gpui::Decorations::Client { tiling } if tiling.is_tiled())
    {
        return true;
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if crate::sys::linux_platform::is_wayland_compositor_sized(window) {
        return true;
    }
    false
}

/// The height of a window that sizes to its content (`SizeToContent="Height"`, `CanResize="False"`).
#[derive(Default)]
pub struct Fit {
    placed: bool,
    max_height: Option<f32>,
    /// The last content size `(width, height)` fitted to, so a compositor that overrides the window size (such as a
    /// tiling window manager) does not trigger repeated resize calls while the content itself has not changed.
    fitted: Option<(Option<f32>, f32)>,
}

impl Fit {
    /// Whether the window still needs `fit_window` for content of `height`: the first placement, or a height
    /// (capped to the work area once placed) that differs from the window's.
    pub fn needs(&self, height: f32, window: &Window) -> bool {
        self.needs_size(None, height, window)
    }

    /// [`Fit::needs`] for a window that also takes its content's `width` (`SizeToContent="WidthAndHeight"`), when
    /// there is one.
    pub fn needs_size(&self, width: Option<f32>, height: f32, window: &Window) -> bool {
        if is_compositor_sized(window) {
            return false;
        }
        let viewport = window.viewport_size();
        self.needs_for_viewport(width, height, (f32::from(viewport.width), f32::from(viewport.height)))
    }

    fn needs_for_viewport(&self, width: Option<f32>, height: f32, viewport: (f32, f32)) -> bool {
        let target = self.max_height.map_or(height, |max| height.min(max));
        if self.placed
            && let Some((last_w, last_h)) = self.fitted
            && (last_h - target).abs() <= 0.5
            && match (last_w, width) {
                (Some(a), Some(b)) => (a - b).abs() <= 0.5,
                (None, None) => true,
                _ => false,
            }
        {
            return false;
        }
        !self.placed || (viewport.1 - target).abs() > 0.5 || width.is_some_and(|w| (viewport.0 - w).abs() > 0.5)
    }
}

/// Resizes the window to `height` (its content's natural height). The first time, it also places the window as
/// `placement` says, by moving it on Windows and X11; elsewhere only its size follows.
pub fn fit_window(fit: &RefCell<Fit>, height: f32, placement: Placement, window: &mut Window, cx: &mut App) {
    fit_window_size(fit, None, height, placement, window, cx);
}

/// [`fit_window`] that also resizes the window to `width` (its content's natural width), when there is one
/// (`SizeToContent="WidthAndHeight"`). Once placed, a new size keeps the window's top left corner, as Avalonia's does.
pub fn fit_window_size(fit: &RefCell<Fit>, width: Option<f32>, height: f32, placement: Placement, window: &mut Window, cx: &mut App) {
    if is_compositor_sized(window) {
        return;
    }
    let viewport = window.viewport_size();
    let requested_width = width;
    let width = width.unwrap_or(f32::from(viewport.width));
    let mut fit = fit.borrow_mut();
    let first = !fit.placed;
    if first {
        fit.placed = true;
        let scale = window.scale_factor();
        let device = |v: f32| (v * scale).round() as i32;
        // X11: where Avalonia's X11 backend places it, which measures the content before it centres the window, then
        // (`CenterScreen`) no taller than the working area of the monitor it landed on. GPUI's display is the whole X
        // screen there, so its work area can't cap the height.
        if crate::native::wm_places_windows(window) {
            let startup = match placement {
                Placement::CenterOwner(Some(owner)) => crate::window_place::Startup::CenterOwner(owner),
                // `CenterOwner` without an owner is `CenterScreen` (`GetEffectiveWindowStartupLocation`).
                Placement::CenterScreen | Placement::CenterOwner(None) => crate::window_place::Startup::CenterScreen,
            };
            let size = (device(width), device(height));
            let placed = match placement {
                Placement::CenterScreen => crate::native::place_unframed_fitted(window, startup, size),
                Placement::CenterOwner(_) => crate::native::place_unframed(window, startup, size).then_some(size.1),
            };
            if let Some(placed) = placed {
                if placed < size.1 {
                    fit.max_height = Some(placed as f32 / scale);
                }
                fit.fitted = Some((requested_width, fit.max_height.map_or(height, |max| height.min(max))));
                return;
            }
        }
        // macOS: no desktop pixels, so the same centring in GPUI's points ([`place_over_owner_in_points`]).
        if let Placement::CenterOwner(Some(owner)) = placement
            && place_over_owner_in_points(owner, (width, height), window, cx)
        {
            fit.fitted = Some((requested_width, height));
            return;
        }
        let work = window.display(cx).map(|d| d.visible_bounds());
        let outer = window_rect(window);
        if let (Placement::CenterScreen, Some(work)) = (placement, work) {
            let frame = outer.map(|(_, _, _, h)| h as f32 / scale - f32::from(viewport.height)).unwrap_or(0.0);
            let available = f32::from(work.size.height) - frame;
            if height > available {
                fit.max_height = Some(available);
            }
        }
        let height = fit.max_height.map_or(height, |max| height.min(max));
        if let Some((x, y, w, h)) = outer {
            let new_w = w + ((width - f32::from(viewport.width)) * scale).round() as i32;
            let new_h = h + ((height - f32::from(viewport.height)) * scale).round() as i32;
            // The work area in desktop pixels: GPUI gives it in the display's logical pixels.
            let work_px = work.map(|b| {
                let px = |v: Pixels| (f32::from(v) * scale).round() as i32;
                (px(b.origin.x), px(b.origin.y), px(b.size.width), px(b.size.height))
            });
            // What the window is centred in: its owner's window rectangle, the work area, or where it is.
            let reference = match placement {
                Placement::CenterOwner(Some(owner)) => owner,
                Placement::CenterScreen => work_px.unwrap_or((x, y, w, h)),
                Placement::CenterOwner(None) => (x, y, w, h),
            };
            let (cx_, cy_) = (reference.0 + reference.2 / 2, reference.1 + reference.3 / 2);
            // `PixelRect.CenterRect`, which drops the half pixel: halving each side first is 1px off for some sizes.
            let (mut nx, mut ny) = crate::window_place::center_rect(reference, (new_w, new_h));
            // Kept on the work area of the display the window opened on, unless the owner is on another one.
            let on_display = |(wx, wy, ww, wh): (i32, i32, i32, i32)| (wx..wx + ww).contains(&cx_) && (wy..wy + wh).contains(&cy_);
            if let Some((wx, wy, ww, wh)) = work_px.filter(|w| on_display(*w)) {
                nx = nx.min(wx + ww - new_w).max(wx);
                ny = ny.min(wy + wh - new_h).max(wy);
            }
            fit.fitted = Some((requested_width, height));
            set_window_rect(window, (nx, ny, new_w, new_h), cx);
            return;
        }
    }
    let height = fit.max_height.map_or(height, |max| height.min(max));
    fit.fitted = Some((requested_width, height));
    if (f32::from(viewport.height) - height).abs() > 0.5 || (f32::from(viewport.width) - width).abs() > 0.5 {
        // Where it couldn't be placed by desktop coordinates, the first size keeps it centred where it opened (macOS).
        if first {
            resize_window_about_center(window, size(px(width), px(height)), cx);
        } else {
            resize_window(window, size(px(width), px(height)));
        }
    }
}

/// Where a window of client `size` goes to be centred on `owner` once its content gave it its size, when the owner's
/// rectangle is in GPUI's points ([`crate::native::OWNER_RECT_IN_POINTS`], macOS; #1556), and GPUI can't move a window
/// it has opened but [`crate::native::set_frame_origin_in_points`] can: the frame (the client area and what the
/// window has around it now), centred on the owner's frame and kept inside the visible area of the window's display
/// ([`crate::window_place::centered_frame_on_owner`], the maths Windows and X11 place a window with). Returns false,
/// leaving the window as it is, elsewhere.
fn place_over_owner_in_points(owner: (i32, i32, i32, i32), (width, height): (f32, f32), window: &mut Window, cx: &mut App) -> bool {
    if !crate::native::OWNER_RECT_IN_POINTS {
        return false;
    }
    let Some(area) = window.display(cx).map(|d| d.visible_bounds()) else { return false };
    let (frame, viewport) = (window.bounds().size, window.viewport_size());
    let round = |v: Pixels| f32::from(v).round() as i32;
    // What surrounds the client area: the title bar.
    let (around_w, around_h) = (f32::from(frame.width - viewport.width), f32::from(frame.height - viewport.height));
    let new_frame = ((width + around_w).ceil() as i32, (height + around_h).ceil() as i32);
    let area = (round(area.origin.x), round(area.origin.y), round(area.size.width), round(area.size.height));
    let (x, y) = crate::window_place::centered_frame_on_owner(owner, new_frame, area);
    // The corner first, then the size: both run on the next turns, in this order, and a resize keeps the corner.
    if !crate::native::set_frame_origin_in_points(window, cx, x, y) {
        return false;
    }
    resize_window(window, size(px(width), px(height)));
    true
}

/// Fits the window to the element it is put in (absolutely, over it): its whole content, as high as it wants to be.
pub fn fit_to_content(fit: Rc<RefCell<Fit>>, placement: Placement) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            let height = f32::from(bounds.size.height);
            if height > 0.0 && fit.borrow().needs(height, window) {
                window.on_next_frame(move |window, cx| fit_window(&fit, height, placement, window, cx));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Measures the element it is put in (absolutely, over it) into `cell`.
pub fn measure(cell: Rc<Cell<f32>>) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| cell.set(f32::from(bounds.size.height)), |_, _, _, _| {}).absolute().inset_0()
}

/// [`measure`] for the element's width.
pub fn measure_width(cell: Rc<Cell<f32>>) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| cell.set(f32::from(bounds.size.width)), |_, _, _, _| {}).absolute().inset_0()
}

/// A `TextBlock` of `size` px: Avalonia rounds each line's height up to whole device pixels (`lh` is the font's line
/// spacing, `Theme::line_height`), with the text at the top of it. At the scale of the window being drawn
/// ([`crate::border::scale`]): a 19px title's 25.3 is 26 at 100% and 32 device pixels at 125%, not 26 × 1.25 (#1436).
pub fn text_block(size: f32, lh: f32) -> gpui::Div {
    div().text_size(px(size)).line_height(px(text_block_line(size, lh)))
}

/// [`text_block`]'s line height in logical pixels, a whole number of device pixels.
pub fn text_block_line(size: f32, lh: f32) -> f32 {
    crate::layout_round::round_up(size * lh, crate::border::scale())
}

#[cfg(test)]
mod tests {
    use super::Fit;

    #[test]
    fn compositor_override_does_not_retrigger_fit_for_unchanged_content() {
        let mut fit = Fit::default();
        assert!(fit.needs_for_viewport(None, 220.0, (400.0, 300.0)));
        fit.placed = true;
        fit.fitted = Some((None, 220.0));
        // Compositor tiled the window to 1920x1080 while content height stayed 220: do not fight it.
        assert!(!fit.needs_for_viewport(None, 220.0, (1920.0, 1080.0)));
        // Content grew (e.g. download progress appeared): fit again.
        assert!(fit.needs_for_viewport(None, 270.0, (400.0, 220.0)));
    }
}
