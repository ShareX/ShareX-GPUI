//! The picture every window shows, and the transport under it.

use crate::controls::tool_button;
use crate::host::PlaysVideo;
use gpui::{div, point, prelude::FluentBuilder, px, size, AnyElement, Bounds, Context, Corners, Div, FontWeight, IntoElement, ParentElement, Pixels, Styled, WeakEntity, Window};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::{hsla, icon, slider::Slider};
use sharex_video_editor::time::{format_time, Time};

/// The transport under the stage.
pub const TRANSPORT_HEIGHT: f32 = 36.0;

/// The largest place in `bounds` for a picture of `shape`, on whole pixels of a screen with `scale` of them to one of the
/// window's, and its size in those.
pub fn place(bounds: Bounds<Pixels>, shape: (f64, f64), scale: f64) -> (Bounds<Pixels>, (u32, u32)) {
    let room = (f64::from(bounds.size.width).max(16.0), f64::from(bounds.size.height).max(16.0));
    let fit = (room.0 / shape.0).min(room.1 / shape.1);
    let device = |v: f64| (v * fit * scale + 0.01).floor().max(2.0);
    let pixels = (device(shape.0), device(shape.1));
    let shown = (pixels.0 / scale, pixels.1 / scale);
    let origin = |start: Pixels, room: Pixels, size: f64| px((((f64::from(start) + (f64::from(room) - size) / 2.0) * scale).round() / scale) as f32);
    let at = point(origin(bounds.origin.x, bounds.size.width, shown.0), origin(bounds.origin.y, bounds.size.height, shown.1));
    (Bounds::new(at, size(px(shown.0 as f32), px(shown.1 as f32))), (pixels.0 as u32, pixels.1 as u32))
}

/// Draws the player's picture at `whole`, and has the next ones made as large as that.
pub fn paint<V: PlaysVideo>(view: &WeakEntity<V>, whole: Bounds<Pixels>, pixels: (u32, u32), window: &mut Window, cx: &mut gpui::App) {
    let picture = view.update(cx, |this, _| {
        // Without a size the player draws nothing. No test here looks at its pictures, and its thread could still be in the
        // graphics driver when the tests end, which crashed software drivers.
        if !cfg!(test) {
            this.viewer().player.set_size(pixels);
        }
        this.viewer().picture.clone()
    });
    window.paint_quad(gpui::fill(whole, gpui::black()));
    if let Ok(Some(image)) = picture {
        let _ = window.paint_image(whole, whole, Corners::default(), image, 0, false);
    }
}

/// The stage: [`picture`] with the transport under it.
pub fn stage<V: PlaysVideo>(this: &V, surface: impl IntoElement, begin: (&'static str, Option<AnyElement>), cx: &mut Context<V>) -> Div {
    div().flex_1().min_w_0().min_h_0().flex().flex_col().child(picture(this, surface, begin)).child(transport(this, None, cx).bg(hsla(c::CHROME)))
}

/// The place with `surface` on it, which has the picture. Over an empty one, or when nothing can be drawn, it says so;
/// `begin` says how to begin, with a button for it.
pub fn picture<V: PlaysVideo>(this: &V, surface: impl IntoElement, begin: (&'static str, Option<AnyElement>)) -> Div {
    let empty = this.project().is_empty();
    let error = this.viewer().player.error();
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .overflow_hidden()
        .bg(hsla(c::DEEP))
        .child(surface.into_any_element())
        .when(empty || error.is_some(), |d| {
            d.flex().items_center().justify_center().child(
                div()
                    .max_w(px(460.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .text_center()
                    .child(icon(if error.is_some() { i::WARNING } else { i::CLAPPERBOARD }, 36.0, c::TEXT_DIM))
                    .child(match error {
                        Some(e) => tr(v::PreviewFailed).replace("{0}", &e),
                        None => begin.0.to_owned(),
                    })
                    .when(empty, |d| d.children(begin.1)),
            )
        })
}

/// The time, the buttons to play and to go somewhere, and the volume with `last` after it.
pub fn transport<V: PlaysVideo>(this: &V, last: Option<AnyElement>, cx: &mut Context<V>) -> Div {
    let any = !this.project().is_empty();
    let playing = this.viewer().player.is_playing();
    let volume = this.viewer().volume();
    let play_tip = tr(if playing { t::AnimatedGifTrimmer_Pause } else { t::AnimatedGifTrimmer_Play });
    let clock = |time: Time, color: Rgba8| div().text_color(hsla(color)).child(format_time(time));
    let position = clock(this.viewer().player.position(), c::WHITE).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD);
    div()
        .flex_none()
        .h(px(TRANSPORT_HEIGHT))
        .px(px(10.0))
        .flex()
        .items_center()
        .child(div().flex_1().flex().items_center().gap(px(6.0)).child(position).child(div().text_color(hsla(c::TEXT_DISABLED)).child("/")).child(clock(this.project().duration(), c::TEXT_DIM)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(tool_button("ve-start", i::ARROW_LEFT_TO_LINE, tr(v::GoToStart), any, false, cx.listener(|this: &mut V, _, _, cx| this.seek(this.ends().0, cx))))
                .child(tool_button("ve-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame), any, false, cx.listener(|this: &mut V, _, _, cx| this.step(-1, cx))))
                .child(tool_button("ve-play", if playing { i::PAUSE } else { i::PLAY }, play_tip, any, false, cx.listener(|this: &mut V, _, _, cx| this.toggle_play(cx))).size(36.0, 28.0).icon_size(20.0))
                .child(tool_button("ve-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame), any, false, cx.listener(|this: &mut V, _, _, cx| this.step(1, cx))))
                .child(tool_button("ve-end", i::ARROW_RIGHT_TO_LINE, tr(v::GoToEnd), any, false, cx.listener(|this: &mut V, _, _, cx| this.seek(this.ends().1, cx)))),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .child(tool_button("ve-mute", if volume > 0.0 { i::VOLUME } else { i::MUTE }, tr(if volume > 0.0 { t::VideoPlayer_Mute } else { t::VideoPlayer_Unmute }), true, false, cx.listener(|this: &mut V, _, _, cx| {
                    this.viewer_mut().toggle_mute();
                    cx.notify();
                })))
                .child(Slider::new("ve-volume", volume, 0.0, 1.0).compact().step(0.01).small_change(0.05).large_change(0.2).width(84.0).name(tr(t::VideoPlayer_Volume)).on_change(sharex_ui::fields::by_value(cx, |this: &mut V, volume: f32, _, cx| {
                    this.viewer_mut().set_volume(volume, false);
                    cx.notify();
                })))
                .children(last),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_in_the_middle_on_whole_pixels() {
        let room = Bounds::new(point(px(10.0), px(20.0)), size(px(401.0), px(300.0)));
        let (whole, pixels) = place(room, (1920.0, 1080.0), 1.5);
        assert_eq!(pixels, (601, 338));
        assert!(whole.left() >= room.left() && whole.right() <= room.right());
        for edge in [whole.left(), whole.top()] {
            let device = f32::from(edge) * 1.5;
            assert!((device - device.round()).abs() < 1e-3, "{device}");
        }
    }
}
