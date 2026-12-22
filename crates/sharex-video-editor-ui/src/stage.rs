//! The stage: the project's picture, with handles on the selected clip, and the transport under it.

use crate::controls::tool_button;
use crate::window::{play_tip, VideoEditorWindow};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Edges, HitboxBehavior, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr, video_editor as v};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::{hsla, icon, slider::Slider};
use sharex_video_editor::compositor::{hit_test, placed};
use sharex_video_editor::model::{Id, Placement, TrackKind};
use sharex_video_editor::time::{format_time, Time};
use std::cell::Cell;
use std::rc::Rc;

/// The room around the picture: enough for the turning handle of a clip that fills it.
const MARGIN: f32 = 34.0;
/// Half a handle's side, and how near the pointer must be to it.
const HANDLE: f32 = 5.0;
const REACH: f32 = 10.0;
/// How far above the clip its turning handle is.
const TURN_ARM: f32 = 26.0;
/// How near the middle or an edge of the canvas a moved clip must come to catch on it, in pixels.
const CATCH: f64 = 7.0;

/// The least and most a picture can be scaled on the stage.
pub const SCALES: (f64, f64) = (0.05, 8.0);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Move,
    /// A corner: the picture grows and shrinks around its middle.
    Scale,
    Turn,
}

#[derive(Clone, Copy, Debug)]
struct StageDrag {
    clip: Id,
    grip: Grip,
    /// Where it began, in pixels of the picture, and the clip's place then.
    from: (f64, f64),
    before: Placement,
}

#[derive(Default)]
pub struct Stage {
    /// Where the picture was last drawn.
    pub area: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<StageDrag>,
    /// The canvas's lines a moved clip caught on: x and y, 0 to 1.
    guides: (Option<f64>, Option<f64>),
}

/// A clip's corners and turning handle on a picture `area` large, in pixels from its corner.
struct Outline {
    corners: [(f64, f64); 4],
    turn: (f64, f64),
    middle: (f64, f64),
}

fn outline(placement: &Placement, media: (u32, u32), area: (f64, f64)) -> Outline {
    let ((x, y), (w, h)) = placed(placement, media, area);
    let (sin, cos) = placement.rotation.to_radians().sin_cos();
    let at = |dx: f64, dy: f64| (x + dx * cos - dy * sin, y + dx * sin + dy * cos);
    let (w, h) = (w / 2.0, h / 2.0);
    Outline { corners: [at(-w, -h), at(w, -h), at(w, h), at(-w, h)], turn: at(0.0, -h - f64::from(TURN_ARM)), middle: (x, y) }
}

/// The clip's place with its middle moved to (`x`, `y`) in canvas widths and heights, caught on the canvas's middle when
/// near. Gives the lines it caught on.
fn moved(before: &Placement, x: f64, y: f64, area: (f64, f64)) -> (Placement, (Option<f64>, Option<f64>)) {
    let catch = |v: f64, size: f64| if (v * size).abs() < CATCH { (0.0, Some(0.5)) } else { (v, None) };
    let ((x, gx), (y, gy)) = (catch(x, area.0), catch(y, area.1));
    (Placement { x: x.clamp(-2.0, 2.0), y: y.clamp(-2.0, 2.0), ..*before }, (gx, gy))
}

/// Degrees from -180 to 180, caught on the quarters when near.
fn turned(degrees: f64) -> f64 {
    let d = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    let quarter = (d / 90.0).round() * 90.0;
    let d = if (d - quarter).abs() < 3.0 { quarter } else { d.round() };
    if d == -180.0 { 180.0 } else { d }
}

impl VideoEditorWindow {
    /// The selected clip on the stage, when one that can be changed is shown now.
    fn staged(&self) -> Option<(Id, Placement, (u32, u32))> {
        let [id] = self.selection[..] else { return None };
        let p = self.project();
        let (t, c) = p.find(id)?;
        let track = &p.tracks[t];
        let clip = &track.clips[c];
        let media = p.media_of(clip)?;
        let time = self.player.position().min(p.duration() - Time(1));
        (track.kind == TrackKind::Visual && !track.locked && !track.hidden && clip.contains(time)).then_some((id, clip.placement, (media.width, media.height)))
    }

    fn stage_down(&mut self, at: (f64, f64), area: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus.clone(), cx);
        let near = |p: (f64, f64)| (p.0 - at.0).hypot(p.1 - at.1) <= f64::from(REACH);
        if let Some((clip, before, media)) = self.staged() {
            let o = outline(&before, media, area);
            let grip = if near(o.turn) { Some(Grip::Turn) } else if o.corners.into_iter().any(near) { Some(Grip::Scale) } else { None };
            if let Some(grip) = grip {
                self.stage.drag = Some(StageDrag { clip, grip, from: at, before });
                return;
            }
        }
        let time = self.player.position().min(self.project().duration() - Time(1));
        let found = hit_test(self.project(), time, (at.0 / area.0, at.1 / area.1));
        self.selection = found.into_iter().collect();
        if let Some((clip, before, _)) = self.staged() {
            self.stage.drag = Some(StageDrag { clip, grip: Grip::Move, from: at, before });
        }
        cx.notify();
    }

    fn stage_drag(&mut self, at: (f64, f64), area: (f64, f64), cx: &mut Context<Self>) {
        let Some(drag) = self.stage.drag else { return };
        let b = drag.before;
        let middle = (area.0 * (0.5 + b.x), area.1 * (0.5 + b.y));
        let place = match drag.grip {
            Grip::Move => {
                let (place, guides) = moved(&b, b.x + (at.0 - drag.from.0) / area.0, b.y + (at.1 - drag.from.1) / area.1, area);
                self.stage.guides = guides;
                place
            }
            Grip::Scale => {
                let reach = |p: (f64, f64)| (p.0 - middle.0).hypot(p.1 - middle.1).max(1.0);
                let scale = (b.scale * reach(at) / reach(drag.from)).clamp(SCALES.0, SCALES.1);
                // Whole percents, and the canvas's own size when near.
                let scale = if (scale - 1.0).abs() < 0.015 { 1.0 } else { (scale * 100.0).round() / 100.0 };
                Placement { scale, ..b }
            }
            Grip::Turn => {
                let angle = |p: (f64, f64)| (p.1 - middle.1).atan2(p.0 - middle.0).to_degrees();
                Placement { rotation: turned(b.rotation + angle(at) - angle(drag.from)), ..b }
            }
        };
        self.edit_open("stage", cx, |p| {
            if let Some(clip) = p.clip_mut(drag.clip) {
                clip.placement = place;
            }
        });
    }

    fn stage_up(&mut self, cx: &mut Context<Self>) {
        if self.stage.drag.take().is_some() {
            self.stage.guides = (None, None);
            self.finish_edit(cx);
        }
    }

    pub(crate) fn render_stage(&mut self, p: &Palette, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let canvas_size = (f64::from(self.project().canvas.width), f64::from(self.project().canvas.height));
        let empty = self.project().is_empty();
        let picture = self.picture.clone().filter(|_| !empty);
        let selected = if self.player.is_playing() { None } else { self.staged() };
        let guides = self.stage.guides;
        let area = self.stage.area.clone();
        let accent = p.accent_icon;
        let view = cx.entity().downgrade();
        let error = self.player.error();
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                // The largest place of the canvas's shape, on whole pixels.
                let scale = f64::from(window.scale_factor());
                let room = ((f64::from(bounds.size.width) - f64::from(MARGIN) * 2.0).max(16.0), (f64::from(bounds.size.height) - f64::from(MARGIN) * 2.0).max(16.0));
                let fit = (room.0 / canvas_size.0).min(room.1 / canvas_size.1);
                let device = |v: f64| (v * fit * scale).round().max(2.0);
                let pixels = (device(canvas_size.0), device(canvas_size.1));
                let shown = (pixels.0 / scale, pixels.1 / scale);
                let origin = |start: Pixels, room: Pixels, size: f64| px((((f64::from(start) + (f64::from(room) - size) / 2.0) * scale).round() / scale) as f32);
                let at = point(origin(bounds.origin.x, bounds.size.width, shown.0), origin(bounds.origin.y, bounds.size.height, shown.1));
                let whole = Bounds::new(at, size(px(shown.0 as f32), px(shown.1 as f32)));
                area.set(whole);
                if empty {
                    return;
                }
                let _ = view.update(cx, |this, _| this.player.set_size((pixels.0 as u32, pixels.1 as u32)));
                window.paint_quad(gpui::fill(whole, gpui::black()));
                if let Some((image, _)) = &picture {
                    let _ = window.paint_image(whole, whole, Corners::default(), image.clone(), 0, false);
                }
                let to = |(x, y): (f64, f64)| point(whole.origin.x + px(x as f32), whole.origin.y + px(y as f32));
                for (guide, across) in [(guides.0, true), (guides.1, false)] {
                    if let Some(g) = guide {
                        let line = if across {
                            Bounds::new(to((shown.0 * g - 0.5, 0.0)), size(px(1.0), whole.size.height))
                        } else {
                            Bounds::new(to((0.0, shown.1 * g - 0.5)), size(whole.size.width, px(1.0)))
                        };
                        window.paint_quad(gpui::fill(line, hsla(accent)));
                    }
                }
                let handles = selected.map(|(_, placement, media)| outline(&placement, media, shown));
                if let Some(o) = &handles {
                    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| paint_outline(o, to, accent, window));
                    let mouse = window.mouse_position();
                    let from = (f64::from(mouse.x - whole.origin.x), f64::from(mouse.y - whole.origin.y));
                    let near = |p: (f64, f64)| (p.0 - from.0).hypot(p.1 - from.1) <= f64::from(REACH);
                    if near(o.turn) {
                        window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                    } else if let Some(i) = o.corners.iter().position(|&c| near(c)) {
                        // The arrow that points away from the middle.
                        let (dx, dy) = (o.corners[i].0 - o.middle.0, o.corners[i].1 - o.middle.1);
                        window.set_cursor_style(if dx * dy >= 0.0 { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ResizeUpRightDownLeft }, &hitbox);
                    }
                }

                let local = move |p: Point<Pixels>| (f64::from(p.x - whole.origin.x), f64::from(p.y - whole.origin.y));
                let (down, drag, up) = (view.clone(), view.clone(), view.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                        let _ = down.update(cx, |this, cx| this.stage_down(local(e.position), shown, window, cx));
                        cx.stop_propagation();
                    }
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = drag.update(cx, |this, cx| {
                        if this.stage.drag.is_some() {
                            if e.pressed_button == Some(MouseButton::Left) { this.stage_drag(local(e.position), shown, cx) } else { this.stage_up(cx) }
                        } else if this.selection.len() == 1 && bounds.contains(&e.position) {
                            // The pointer's look follows the handles.
                            cx.notify();
                        }
                    });
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = up.update(cx, |this, cx| this.stage_up(cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .bg(hsla(p.background_main))
                    .child(surface)
                    .when(empty || error.is_some(), |d| {
                        d.flex().items_center().justify_center().child(
                            div()
                                .max_w(px(460.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(12.0))
                                .text_center()
                                .child(icon(if error.is_some() { i::WARNING } else { i::CLAPPERBOARD }, 40.0, p.text_secondary))
                                .child(match error {
                                    Some(e) => tr(v::PreviewFailed).replace("{0}", &e),
                                    None => tr(v::StageEmpty).to_owned(),
                                }),
                        )
                    }),
            )
            .child(self.transport(p, cx))
    }

    fn transport(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let any = !self.project().is_empty();
        let playing = self.player.is_playing();
        let volume = self.volume();
        // Figures of one width, so the time doesn't wander while it runs.
        let clock = |time: Time, color: Rgba8| div().text_color(hsla(color)).child(format_time(time));
        div()
            .flex_none()
            .h(px(42.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .child(div().flex_1().flex().items_center().gap(px(6.0)).child(clock(self.player.position(), p.text)).child("/").child(clock(self.project().duration(), p.text_secondary)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(tool_button("ve-start", i::ARROW_LEFT_TO_LINE, tr(v::GoToStart), any, false, cx.listener(|this, _, _, cx| this.seek(Time::ZERO, cx))))
                    .child(tool_button("ve-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame), any, false, cx.listener(|this, _, _, cx| this.step_frames(-1, cx))))
                    .child(tool_button("ve-play", if playing { i::PAUSE } else { i::PLAY }, play_tip(playing), any, false, cx.listener(|this, _, _, cx| this.toggle_play(cx))).size(36.0).icon_size(20.0))
                    .child(tool_button("ve-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame), any, false, cx.listener(|this, _, _, cx| this.step_frames(1, cx))))
                    .child(tool_button("ve-end", i::ARROW_RIGHT_TO_LINE, tr(v::GoToEnd), any, false, cx.listener(|this, _, _, cx| {
                        let end = this.project().duration();
                        this.seek(end, cx);
                    }))),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(tool_button("ve-mute", if volume > 0.0 { i::VOLUME } else { i::MUTE }, tr(if volume > 0.0 { t::VideoPlayer_Mute } else { t::VideoPlayer_Unmute }), true, false, cx.listener(|this, _, _, cx| {
                        let on = this.volume() > 0.0;
                        this.set_volume(1.0, on, cx);
                    })))
                    .child(Slider::new("ve-volume", volume, 0.0, 1.0).step(0.01).small_change(0.05).large_change(0.2).width(84.0).height(24.0).name(tr(v::PreviewVolume)).on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, v: f32, _, cx| this.set_volume(v, false, cx)))),
            )
    }
}

fn paint_outline(o: &Outline, to: impl Fn((f64, f64)) -> Point<Pixels>, accent: Rgba8, window: &mut Window) {
    let stroke = |points: &[(f64, f64)], width: f32, color: Rgba8, window: &mut Window| {
        let mut path = gpui::PathBuilder::stroke(px(width));
        path.move_to(to(points[0]));
        points[1..].iter().for_each(|&p| path.line_to(to(p)));
        if let Ok(path) = path.build() {
            window.paint_path(path, hsla(color));
        }
    };
    let c = o.corners;
    let ring = [c[0], c[1], c[2], c[3], c[0]];
    let top = ((c[0].0 + c[1].0) / 2.0, (c[0].1 + c[1].1) / 2.0);
    // A dark line under the bright one shows on any picture.
    for (width, color) in [(3.0, Rgba8::argb(0x80000000)), (1.5, accent)] {
        stroke(&ring, width, color, window);
        stroke(&[top, o.turn], width, color, window);
    }
    for (at, radius) in c.iter().map(|&c| (c, 2.0)).chain([(o.turn, HANDLE)]) {
        let b = Bounds::new(to((at.0 - f64::from(HANDLE), at.1 - f64::from(HANDLE))), size(px(HANDLE * 2.0), px(HANDLE * 2.0)));
        window.paint_quad(gpui::quad(b, Corners::all(px(radius)), gpui::white(), Edges::all(px(1.5)), hsla(accent), gpui::BorderStyle::Solid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_clip_catches_on_the_middle() {
        let b = Placement { x: 0.2, ..Default::default() };
        let (p, guides) = moved(&b, 0.005, 0.3, (1000.0, 500.0));
        assert_eq!((p.x, p.y, guides), (0.0, 0.3, (Some(0.5), None)));
    }

    #[test]
    fn turning_catches_on_the_quarters() {
        assert_eq!(turned(2.0), 0.0);
        assert_eq!(turned(88.0), 90.0);
        assert_eq!(turned(200.4), -160.0);
        assert_eq!(turned(-181.0), 180.0);
        assert_eq!(turned(44.6), 45.0);
    }

    #[test]
    fn the_outline_turns_with_the_clip() {
        let p = Placement { rotation: 90.0, scale: 0.5, ..Default::default() };
        let o = outline(&p, (200, 100), (400.0, 200.0));
        // 200 x 100 around (200, 100), a quarter turn: 100 x 200.
        assert!((o.corners[0].0 - 250.0).abs() < 1e-9 && o.corners[0].1.abs() < 1e-9);
        assert!((o.turn.0 - (250.0 + f64::from(TURN_ARM))).abs() < 1e-9);
    }
}
