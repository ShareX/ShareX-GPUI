//! Border widths at the window's scale, rounded as Avalonia rounds a `Border`'s `BorderThickness` (#1080).
//!
//! Avalonia's `Border` rounds its thickness to whole device pixels with layout rounding on
//! (`LayoutHelper.RoundLayoutThickness`: .NET `Math.Round`, halves to even), for its layout and its painting alike. So a
//! 1px border is 1 device pixel at 100% and 125% (1.25 rounds to 1) and 2 at 150% (1.5 rounds to 2); a 2px one is 2,
//! 2 and 3. Its outer edge is the element's own (rounded) edge, and the content is inset by the rounded width. GPUI
//! rounds a border width to device pixels too (`round_stroke_to_device_pixel`, for its layout and its quads), but
//! halves toward zero, so `border_1()` stays 1 device pixel at 150%. A width from here is a whole number of device
//! pixels, which GPUI keeps as it is, still crisp.
//!
//! The scale is the window's: a view's `render` records it first ([`set_scale`]), and the elements it and the views
//! inside it build that frame read it ([`scale`]). GPUI draws one window at a time on one thread, and a view renders
//! only while its window draws, so the value is that window's. The builders that make most bordered controls
//! ([`crate::fields::text_box`] and the like) take no `Window`, which is why the scale comes this way and not as an
//! argument. Until a view sets it, it is 1, which is GPUI's own width at 100%.

use std::cell::Cell;

use gpui::{px, Pixels, Styled, Window};

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
}

/// Records `window`'s scale for the borders built after it on this thread. Every view's `render` calls it first, so
/// the views it holds, which render while it draws, find it set (the `scaled_borders_everywhere` test checks it).
pub fn set_scale(window: &Window) {
    SCALE.with(|s| s.set(window.scale_factor()));
}

/// The scale of the window whose view rendered last on this thread ([`set_scale`]); 1 before any did.
pub fn scale() -> f32 {
    SCALE.with(Cell::get)
}

/// A `BorderThickness` of `value` logical pixels at `scale` in logical pixels: the nearest whole device pixel, halves to
/// even (`LayoutHelper.RoundLayoutThickness`). At 100% it is `value` itself.
pub fn width_at(value: f32, scale: f32) -> f32 {
    crate::layout_round::round(value, scale)
}

/// [`width_at`] at the current window's [`scale`], for [`ScaledBorder`]. Code that has the `Window` (a `paint_quad`,
/// an event handler) takes `width_at(value, window.scale_factor())` instead.
fn width(value: f32) -> Pixels {
    px(width_at(value, scale()))
}

/// Borders whose widths round as Avalonia's do, in place of GPUI's `border_1()`, `border_t_1()` and the like.
pub trait ScaledBorder: Styled + Sized {
    /// All four sides `value` logical pixels wide, rounded at the window's scale ([`width_at`], at [`scale`]).
    fn scaled_border(self, value: f32) -> Self {
        self.border(width(value))
    }

    /// The top side, as [`ScaledBorder::scaled_border`].
    fn scaled_border_t(self, value: f32) -> Self {
        self.border_t(width(value))
    }

    /// The bottom side, as [`ScaledBorder::scaled_border`].
    fn scaled_border_b(self, value: f32) -> Self {
        self.border_b(width(value))
    }

    /// The left side, as [`ScaledBorder::scaled_border`].
    fn scaled_border_l(self, value: f32) -> Self {
        self.border_l(width(value))
    }

    /// The right side, as [`ScaledBorder::scaled_border`].
    fn scaled_border_r(self, value: f32) -> Self {
        self.border_r(width(value))
    }
}

impl<T: Styled> ScaledBorder for T {}

/// `Border.tool-panel.docked-top-toolbar`: a toolbar docked under the window's top edge, padding 8, the panel
/// background, a 1px border on every side but the top, and radius 4 at the bottom corners.
pub trait DockedTopToolbar: ScaledBorder {
    fn docked_top_toolbar(self, p: &sharex_theme::Palette) -> Self {
        self.p(gpui::px(8.0))
            .bg(crate::hsla(p.background_panel))
            .scaled_border_l(1.0)
            .scaled_border_r(1.0)
            .scaled_border_b(1.0)
            .border_color(crate::hsla(p.border))
            .rounded_bl(gpui::px(4.0))
            .rounded_br(gpui::px(4.0))
    }
}

impl<T: Styled> DockedTopToolbar for T {}

#[cfg(test)]
mod tests {
    use super::width_at;

    /// GPUI's rounding of a border width to device pixels: half toward zero, at least one.
    fn gpui_device(logical: f32, scale: f32) -> f32 {
        let x = logical * scale;
        (x - 0.5).ceil().max(1.0)
    }

    #[test]
    fn widths_round_as_avalonia_border_thickness() {
        // (logical width, scale, device pixels in the reference).
        for (value, scale, device) in [
            (1.0, 1.0, 1.0),
            (1.0, 1.25, 1.0),
            (1.0, 1.5, 2.0),
            (1.0, 1.75, 2.0),
            (1.0, 2.0, 2.0),
            (1.0, 2.5, 2.0),
            (2.0, 1.25, 2.0),
            (2.0, 1.5, 3.0),
            (2.0, 1.75, 4.0),
            (2.0, 2.0, 4.0),
        ] {
            let w = width_at(value, scale);
            assert_eq!(gpui_device(w, scale), device, "{value}px at {scale}");
        }
    }

    #[test]
    fn at_100_percent_the_width_is_unchanged() {
        for value in [1.0, 2.0, 3.0] {
            assert_eq!(width_at(value, 1.0), value);
        }
    }
}
