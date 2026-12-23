//! Wayland `wlr-layer-shell` helpers for screen recording overlays and floating bars (Linux only).

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{WindowKind, px};

/// Whether the current session uses GPUI's Wayland backend (`WAYLAND_DISPLAY` non-empty).
pub fn use_layer_shell() -> bool {
    sharex_region::on_wayland()
}

/// Full-output overlay layer surface covering the whole monitor on `Layer::Overlay`.
pub fn fullscreen_overlay_kind(
    namespace: &'static str,
    keyboard_on_demand: bool,
) -> Option<WindowKind> {
    Some(WindowKind::LayerShell(LayerShellOptions {
        namespace: namespace.into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        exclusive_zone: Some(px(-1.0)),
        exclusive_edge: None,
        margin: None,
        keyboard_interactivity: if keyboard_on_demand {
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        },
    }))
}

/// Top-left-anchored floating layer surface positioned by monitor-local logical margins.
pub fn floating_bar_kind(
    namespace: &'static str,
    top: f32,
    left: f32,
    keyboard_on_demand: bool,
) -> Option<WindowKind> {
    Some(WindowKind::LayerShell(LayerShellOptions {
        namespace: namespace.into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::LEFT,
        exclusive_zone: Some(px(-1.0)),
        exclusive_edge: None,
        margin: Some((px(top.max(0.0)), px(0.0), px(0.0), px(left.max(0.0)))),
        keyboard_interactivity: if keyboard_on_demand {
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        },
    }))
}

/// Restricts pointer/touch input on a layer surface to `rects` (window-local logical pixels).
/// Passing `Some(&[])` makes the entire surface click-through.
pub fn set_input_region(window: &gpui::Window, rects: Option<&[gpui::Bounds<gpui::Pixels>]>) {
    window.set_input_region(rects);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_overlay_covers_all_edges_and_ignores_panels() {
        let Some(WindowKind::LayerShell(opts)) =
            fullscreen_overlay_kind("sharex-record-border", false)
        else {
            panic!("expected layer-shell options");
        };
        assert_eq!(opts.namespace, "sharex-record-border");
        assert_eq!(opts.layer, Layer::Overlay);
        assert_eq!(
            opts.anchor,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT
        );
        assert_eq!(opts.exclusive_zone, Some(px(-1.0)));
        assert_eq!(opts.margin, None);
        assert_eq!(opts.keyboard_interactivity, KeyboardInteractivity::None);

        let Some(WindowKind::LayerShell(interactive)) =
            fullscreen_overlay_kind("sharex-record-overlay", true)
        else {
            panic!("expected layer-shell options");
        };
        assert_eq!(
            interactive.keyboard_interactivity,
            KeyboardInteractivity::OnDemand
        );
    }

    #[test]
    fn floating_bar_anchors_top_left_with_non_negative_margins() {
        let Some(WindowKind::LayerShell(opts)) =
            floating_bar_kind("sharex-record-bar", -12.0, 240.5, true)
        else {
            panic!("expected layer-shell options");
        };
        assert_eq!(opts.namespace, "sharex-record-bar");
        assert_eq!(opts.layer, Layer::Overlay);
        assert_eq!(opts.anchor, Anchor::TOP | Anchor::LEFT);
        assert_eq!(opts.exclusive_zone, Some(px(-1.0)));
        assert_eq!(
            opts.margin,
            Some((px(0.0), px(0.0), px(0.0), px(240.5)))
        );
        assert_eq!(opts.keyboard_interactivity, KeyboardInteractivity::OnDemand);
    }
}
