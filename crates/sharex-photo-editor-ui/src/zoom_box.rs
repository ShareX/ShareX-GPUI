//! The status bar's zoom percentage (`_zoomBox`): the view's zoom, which can be typed over.

use crate::window::PhotoEditorWindow;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{div, px, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Styled, Subscription, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_ui::hsla;
use sharex_ui::text_undo::SetText as _;

pub(crate) struct ZoomBox {
    state: Entity<InputState>,
    _subscription: Subscription,
}

/// The zoom a typed percentage asks for: a number above 0, with or without a percent sign. A comma is the decimal
/// separator unless a point is there too or three digits follow it (`1,600`), where it groups thousands.
fn parse_zoom(text: &str) -> Option<f64> {
    let text = text.replace('%', "");
    let text = text.trim();
    let groups = text.contains('.') || text.split_once(',').is_some_and(|(_, rest)| rest.len() == 3);
    let text = if groups { text.replace(',', "") } else { text.replace(',', ".") };
    text.parse::<f64>().ok().filter(|p| p.is_finite() && *p > 0.0).map(|p| p / 100.0)
}

impl ZoomBox {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<PhotoEditorWindow>) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&state, window, |v, _, e: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = e {
                v.zoom_typed(window, cx);
            }
        });
        ZoomBox { state, _subscription: subscription }
    }

    /// Whether the box has the keyboard (typing there isn't a shortcut).
    pub(crate) fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.state.read(cx).focus_handle(cx).is_focused(window)
    }
}

impl PhotoEditorWindow {
    /// Enter in the box (`_zoomBox.KeyDown`): zooms to the percentage around the middle of the canvas, and the canvas
    /// takes the keyboard back. Text that isn't one leaves the zoom as it is.
    fn zoom_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        if let Some(zoom) = parse_zoom(&self.zoom_box.state.read(cx).value()) {
            let view = &mut self.docs[i].view;
            view.zoom_at(zoom, (view.viewport.0 / 2.0, view.viewport.1 / 2.0));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The box, 54 by 18 with no border, showing the zoom unless it is being typed in (`RefreshStatus`).
    pub(crate) fn zoom_box_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.zoom_box.state.clone();
        let view = self.active.map(|i| &self.docs[i].view);
        let enabled = view.is_some();
        let text = view.map(|v| format!("{}%", crate::documents::format_zoom(v.zoom * 100.0, 2))).unwrap_or_default();
        if !self.zoom_box.typing(window, cx) || !enabled {
            state.set_text_if_changed(text, window, cx);
        }
        div()
            .id("pe-zoom-box")
            .w(px(54.0))
            .h(px(18.0))
            .px(px(4.0))
            // The kit's line is 20 high: centred, it goes a pixel past the box above and below.
            .flex()
            .items_center()
            .rounded(px(2.0))
            .overflow_hidden()
            .bg(hsla(c::FIELD))
            .text_color(hsla(c::TEXT))
            .child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(
                    Input::new(&state).appearance(false).px_0().h(px(20.0)).text_size(px(m::SMALL_FONT_SIZE)).disabled(!enabled),
                    tr(s::PhotoEditorWindow_ZoomLevel),
                ),
                &state,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_zoom;

    #[test]
    fn a_typed_percentage_is_a_zoom() {
        assert_eq!(parse_zoom("150"), Some(1.5));
        assert_eq!(parse_zoom(" 50 % "), Some(0.5));
        assert_eq!(parse_zoom("12.5%"), Some(0.125));
        assert_eq!(parse_zoom("12,5%"), Some(0.125));
        assert_eq!(parse_zoom("1,600%"), Some(16.0));
        assert_eq!(parse_zoom("1,600.5"), Some(16.005));
        for text in ["", "%", "abc", "0", "-20", "inf", "NaN"] {
            assert_eq!(parse_zoom(text), None, "{text}");
        }
    }
}
