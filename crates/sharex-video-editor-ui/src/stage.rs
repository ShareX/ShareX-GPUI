//! The stage: the project's picture, with handles on the selected clip, and the transport under it.

use crate::controls::tool_button;
use crate::layout;
use crate::window::{play_tip, VideoEditorWindow};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Edges, HitboxBehavior, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::{hsla, icon, slider::Slider};
use sharex_video_editor::model::{Clip, Content, Id, Placement, Region, Shape, ZOOMS};
use sharex_video_editor::scene;
use sharex_video_editor::time::{format_time, Time};
use std::cell::Cell;
use std::rc::Rc;

/// Half a handle's side, and how near the pointer must be to it.
const HANDLE: f32 = 5.0;
const REACH: f32 = 10.0;
/// How far above the clip its turning handle is, or below its upper edge where there is no room above.
const TURN_ARM: f32 = 26.0;
/// How near the middle or an edge of the canvas a moved clip must come to catch on it, in pixels.
const CATCH: f64 = 7.0;

/// The least and most a picture can be scaled on the stage.
pub const SCALES: (f64, f64) = (0.05, 8.0);
/// How far a picture's middle can be from the canvas's, in canvas widths and heights.
pub const FARTHEST: f64 = 2.0;
/// The least width and height of a shape or region, in canvas heights.
const SHORTEST: f64 = 0.02;
/// The least a zoom that does anything moves in.
pub const LEAST_ZOOM: f64 = 1.05;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Move,
    /// A corner: the picture grows and shrinks around its middle.
    Scale,
    /// A corner of a box whose sides change one by one: the opposite corner stays.
    Corner { opposite: (f64, f64) },
    /// One end of a line; the other stays. True for the end it points to.
    End { other: (f64, f64), tip: bool },
    Turn,
}

#[derive(Clone, Copy, Debug)]
struct StageDrag {
    clip: Id,
    grip: Grip,
    /// Where it began, in pixels of the picture, and the clip's place then.
    from: (f64, f64),
    before: Staged,
    /// Whether it has gone far enough to be more than a click.
    moving: bool,
}

#[derive(Default)]
pub struct Stage {
    /// Where the picture was last drawn.
    pub area: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<StageDrag>,
    /// Where the lines through the canvas's middle are that a moved clip caught on: x and y of the picture, 0 to 1.
    guides: (Option<f64>, Option<f64>),
}

/// What the handles of a clip change.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Handles {
    /// Corners that scale, and a turn.
    Picture,
    /// Corners that change each side, and a turn.
    Box,
    /// The two ends of a line.
    Line,
    /// Corners that scale, for the frame of a zoom.
    Frame,
}

/// The selected clip on the stage, in pixels of the picture.
#[derive(Clone, Copy, Debug)]
struct Staged {
    clip: Id,
    handles: Handles,
    placement: Placement,
    center: (f64, f64),
    /// A shape's own, without the room its picture has around it.
    size: (f64, f64),
    /// The pixels of what is as large as the canvas's height at scale 1.
    unit: f64,
    rotation: f64,
    /// How much larger a zoom shows it.
    view: f64,
}

/// A clip's corners and turning handle, in pixels of the picture.
struct Outline {
    corners: [(f64, f64); 4],
    turn: Option<(f64, f64)>,
    middle: (f64, f64),
    /// The ends of a line, in place of the corners.
    ends: Option<[(f64, f64); 2]>,
}

/// The outline of a clip on a picture of `area` pixels.
fn outline(s: &Staged, area: (f64, f64)) -> Outline {
    let (sin, cos) = s.rotation.to_radians().sin_cos();
    let at = |dx: f64, dy: f64| (s.center.0 + dx * cos - dy * sin, s.center.1 + dx * sin + dy * cos);
    let (w, h) = (s.size.0 / 2.0, s.size.1 / 2.0);
    // The picture fills the stage: a handle beside it could not be reached.
    let (arm, reach) = (f64::from(TURN_ARM), f64::from(HANDLE));
    let above = at(0.0, -h - arm);
    let fits = (reach..=area.0 - reach).contains(&above.0) && (reach..=area.1 - reach).contains(&above.1);
    let turn = if fits { above } else { at(0.0, -h + arm.min(h * 0.6)) };
    Outline {
        corners: [at(-w, -h), at(w, -h), at(w, h), at(-w, h)],
        turn: matches!(s.handles, Handles::Picture | Handles::Box).then_some(turn),
        middle: s.center,
        ends: (s.handles == Handles::Line).then(|| [at(-w, 0.0), at(w, 0.0)]),
    }
}

/// The clip's place with its middle moved to (`x`, `y`) in canvas widths and heights, caught on the canvas's middle when
/// near. Gives whether it caught, across and down. `canvas` is the canvas's size in pixels, as a zoom shows it.
fn moved(before: &Placement, x: f64, y: f64, canvas: (f64, f64)) -> (Placement, (bool, bool)) {
    let catch = |v: f64, size: f64| if (v * size).abs() < CATCH { (0.0, true) } else { (v, false) };
    let ((x, across), (y, down)) = (catch(x, canvas.0), catch(y, canvas.1));
    (Placement { x: x.clamp(-FARTHEST, FARTHEST), y: y.clamp(-FARTHEST, FARTHEST), ..*before }, (across, down))
}

/// Degrees from -180 to 180, caught on the quarters when near.
fn caught(degrees: f64) -> f64 {
    let d = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    let quarter = (d / 90.0).round() * 90.0;
    let d = if (d - quarter).abs() < 3.0 { quarter } else { d };
    if d == -180.0 { 180.0 } else { d }
}

/// [`caught`], in whole degrees.
fn turned(degrees: f64) -> f64 {
    let d = caught(degrees).round();
    if d == -180.0 { 180.0 } else { d }
}

/// The middle, length and turn of a line with one end dragged to `at`, `tip` when it is the end it points to. The `other`
/// end stays exactly where it is, also when the turn catches or the line can't get shorter.
fn stretched(other: (f64, f64), at: (f64, f64), tip: bool, shortest: f64) -> ((f64, f64), f64, f64) {
    let way = if tip { 1.0 } else { -1.0 };
    let (dx, dy) = ((at.0 - other.0) * way, (at.1 - other.1) * way);
    let (length, rotation) = (dx.hypot(dy).max(shortest), caught(dy.atan2(dx).to_degrees()));
    let (sin, cos) = rotation.to_radians().sin_cos();
    let half = length / 2.0 * way;
    ((other.0 + cos * half, other.1 + sin * half), length, rotation)
}

impl VideoEditorWindow {
    /// The time of the picture on the stage: the pointer's on the timeline, or the playhead's.
    fn shown_time(&self) -> Time {
        self.peeked().unwrap_or_else(|| self.player.position()).min(self.project().duration() - Time(1))
    }

    /// The zoom left out of the picture: the selected one, whose frame the stage shows instead.
    pub(crate) fn bypassed(&self) -> Option<Id> {
        let [id] = self.selection[..] else { return None };
        self.project().clip(id).filter(|c| matches!(c.content, Content::Zoom(_))).map(|c| c.id)
    }

    /// The selected clip on a picture of `area` pixels, when one that can be changed is shown now.
    fn staged(&self, area: (f64, f64)) -> Option<Staged> {
        let [id] = self.selection[..] else { return None };
        let p = self.project();
        let time = self.shown_time();
        let (t, c) = p.find(id)?;
        let clip = &p.tracks[t].clips[c];
        if p.tracks[t].locked || p.tracks[t].hidden || !clip.contains(time) {
            return None;
        }
        if let Content::Zoom(zoom) = &clip.content {
            // What it shows at its largest.
            let scale = zoom.amount.max(1.0);
            let keep = |v: f64| v.clamp(0.5 / scale, 1.0 - 0.5 / scale);
            let (x, y) = scene::zoom_center(p, t, zoom, time);
            let center = (keep(x) * area.0, keep(y) * area.1);
            return Some(Staged { clip: id, handles: Handles::Frame, placement: clip.placement, center, size: (area.0 / scale, area.1 / scale), unit: area.1, rotation: 0.0, view: 1.0 });
        }
        let item = scene::items(p, time, area, None).into_iter().find(|i| i.clip.id == id)?;
        let handles = match &clip.content {
            Content::Shape(s) if s.kind.is_line() => Handles::Line,
            Content::Shape(_) | Content::Region(_) => Handles::Box,
            _ => Handles::Picture,
        };
        // The handles are on the shape itself: a line is held by its ends, not beside them.
        let around = if let Content::Shape(s) = &clip.content { scene::shape_margin(s) * 2.0 * item.unit } else { 0.0 };
        let size = ((item.size.0 - around).max(0.0), (item.size.1 - around).max(0.0));
        Some(Staged { clip: id, handles, placement: clip.placement, center: item.center, size, unit: item.unit, rotation: item.rotation, view: item.view })
    }

    fn stage_down(&mut self, at: (f64, f64), area: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus.clone(), cx);
        let near = |p: (f64, f64)| (p.0 - at.0).hypot(p.1 - at.1) <= f64::from(REACH);
        // The handles aren't shown while the project plays.
        if let Some(before) = self.staged(area).filter(|_| !self.player.is_playing()) {
            let o = outline(&before, area);
            let grip = if o.turn.is_some_and(near) {
                Some(Grip::Turn)
            } else if let Some(ends) = o.ends {
                ends.iter().position(|&e| near(e)).map(|i| Grip::End { other: ends[1 - i], tip: i == 1 })
            } else {
                o.corners.iter().position(|&c| near(c)).map(|i| if before.handles == Handles::Box { Grip::Corner { opposite: o.corners[(i + 2) % 4] } } else { Grip::Scale })
            };
            // The frame of a zoom is moved from anywhere inside it.
            let inside = |c: &(f64, f64)| (at.0 - c.0).abs() <= before.size.0 / 2.0 && (at.1 - c.1).abs() <= before.size.1 / 2.0;
            let grip = grip.or_else(|| (before.handles == Handles::Frame && inside(&before.center)).then_some(Grip::Move));
            if let Some(grip) = grip {
                self.stage.drag = Some(StageDrag { clip: before.clip, grip, from: at, before, moving: false });
                return;
            }
        }
        let bypass = self.bypassed().filter(|_| !self.player.is_playing());
        let found = scene::hit_test(self.project(), self.shown_time(), (at.0 / area.0, at.1 / area.1), bypass);
        self.selection = found.into_iter().collect();
        if let Some(before) = self.staged(area) {
            self.stage.drag = Some(StageDrag { clip: before.clip, grip: Grip::Move, from: at, before, moving: false });
        }
        cx.notify();
    }

    fn stage_drag(&mut self, at: (f64, f64), area: (f64, f64), cx: &mut Context<Self>) {
        let Some(drag) = &mut self.stage.drag else { return };
        drag.moving |= !layout::is_click(at.0 - drag.from.0, at.1 - drag.from.1);
        let StageDrag { clip, grip, from, before, moving } = *drag;
        if !moving {
            return;
        }
        let b = before.placement;
        // Pixels of the picture to canvas widths and heights, as a zoom shows them.
        let (across, down) = (area.0 * before.view, area.1 * before.view);
        let reach = |p: (f64, f64)| (p.0 - before.center.0).hypot(p.1 - before.center.1).max(1.0);
        // The place with its middle at a point.
        let around = |middle: (f64, f64)| (b.x + (middle.0 - before.center.0) / across, b.y + (middle.1 - before.center.1) / down);
        let change: Box<dyn FnOnce(&mut Clip)> = match (grip, before.handles) {
            (Grip::Move, Handles::Frame) => {
                let (x, y) = ((before.center.0 + at.0 - from.0) / area.0, (before.center.1 + at.1 - from.1) / area.1);
                Box::new(move |c| {
                    if let Content::Zoom(z) = &mut c.content {
                        let edge = 0.5 / z.amount.max(1.0);
                        (z.x, z.y) = (x.clamp(edge, 1.0 - edge), y.clamp(edge, 1.0 - edge));
                        // It stays where it is put.
                        z.follow = false;
                    }
                })
            }
            (Grip::Scale, Handles::Frame) => {
                let amount = (area.0 / (before.size.0 * reach(at) / reach(from))).clamp(LEAST_ZOOM, ZOOMS.1);
                Box::new(move |c| {
                    if let Content::Zoom(z) = &mut c.content {
                        z.amount = (amount * 20.0).round() / 20.0;
                    }
                })
            }
            (Grip::Move, _) => {
                let (place, caught) = moved(&b, b.x + (at.0 - from.0) / across, b.y + (at.1 - from.1) / down, (across, down));
                let middle = ((before.center.0 - b.x * across) / area.0, (before.center.1 - b.y * down) / area.1);
                self.stage.guides = (caught.0.then_some(middle.0), caught.1.then_some(middle.1));
                Box::new(move |c| c.placement = place)
            }
            (Grip::Scale, _) => {
                let scale = (b.scale * reach(at) / reach(from)).clamp(SCALES.0, SCALES.1);
                // Whole percents, and the canvas's own size when near.
                let scale = if (scale - 1.0).abs() < 0.015 { 1.0 } else { (scale * 100.0).round() / 100.0 };
                Box::new(move |c| c.placement.scale = scale)
            }
            (Grip::Turn, _) => {
                let angle = |p: (f64, f64)| (p.1 - before.center.1).atan2(p.0 - before.center.0).to_degrees();
                let rotation = turned(b.rotation + angle(at) - angle(from));
                Box::new(move |c| c.placement.rotation = rotation)
            }
            (Grip::Corner { opposite }, _) => {
                let (sin, cos) = before.rotation.to_radians().sin_cos();
                let (dx, dy) = (at.0 - opposite.0, at.1 - opposite.1);
                let (w, h) = ((dx * cos + dy * sin).abs(), (dy * cos - dx * sin).abs());
                let (x, y) = around(((at.0 + opposite.0) / 2.0, (at.1 + opposite.1) / 2.0));
                let unit = before.unit;
                Box::new(move |c| {
                    (c.placement.x, c.placement.y) = (x, y);
                    match &mut c.content {
                        Content::Shape(Shape { width, height, .. }) | Content::Region(Region { width, height, .. }) => (*width, *height) = ((w / unit).max(SHORTEST), (h / unit).max(SHORTEST)),
                        _ => {}
                    }
                })
            }
            (Grip::End { other, tip }, _) => {
                let Some(Content::Shape(shape)) = self.project().clip(clip).map(|c| &c.content) else { return };
                // An arrow is longer than its width says, for its head.
                let (head, unit) = (scene::shape_room(shape) - scene::shape_margin(shape) * 2.0, before.unit);
                let (middle, length, rotation) = stretched(other, at, tip, (SHORTEST + head) * unit);
                let (x, y) = around(middle);
                Box::new(move |c| {
                    (c.placement.x, c.placement.y, c.placement.rotation) = (x, y, rotation);
                    if let Content::Shape(s) = &mut c.content {
                        s.width = (length / unit - head).max(SHORTEST);
                    }
                })
            }
        };
        self.edit_open("stage", cx, |p| {
            if let Some(c) = p.clip_mut(clip) {
                change(c);
            }
        });
    }

    /// How far from the left of the picture the ends of the selected line are.
    #[cfg(test)]
    pub(crate) fn staged_ends(&self) -> Option<(f64, f64)> {
        let size = self.stage.area.get().size;
        let area = (f64::from(size.width), f64::from(size.height));
        outline(&self.staged(area)?, area).ends.map(|[a, z]| (a.0, z.0))
    }

    /// Whether something is dragged on the stage.
    pub(crate) fn is_stage_dragged(&self) -> bool {
        self.stage.drag.is_some()
    }

    fn stage_up(&mut self, cx: &mut Context<Self>) {
        if self.stage.drag.take().is_some() {
            self.stage.guides = (None, None);
            self.finish_edit(cx);
        }
    }

    pub(crate) fn render_stage(&mut self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let canvas_size = (f64::from(self.project().canvas.width), f64::from(self.project().canvas.height));
        let empty = self.project().is_empty();
        let picture = self.picture.clone().filter(|_| !empty);
        let playing = self.player.is_playing();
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
                let room = (f64::from(bounds.size.width).max(16.0), f64::from(bounds.size.height).max(16.0));
                let fit = (room.0 / canvas_size.0).min(room.1 / canvas_size.1);
                let device = |v: f64| (v * fit * scale + 0.01).floor().max(2.0);
                let pixels = (device(canvas_size.0), device(canvas_size.1));
                let shown = (pixels.0 / scale, pixels.1 / scale);
                let origin = |start: Pixels, room: Pixels, size: f64| px((((f64::from(start) + (f64::from(room) - size) / 2.0) * scale).round() / scale) as f32);
                let at = point(origin(bounds.origin.x, bounds.size.width, shown.0), origin(bounds.origin.y, bounds.size.height, shown.1));
                let whole = Bounds::new(at, size(px(shown.0 as f32), px(shown.1 as f32)));
                area.set(whole);
                if empty {
                    return;
                }
                // Without a size the player draws nothing. No test here looks at its pictures, and its thread could still be in the
                // graphics driver when the tests end, which crashed software drivers.
                if !cfg!(test) {
                    let _ = view.update(cx, |this, _| this.player.set_size((pixels.0 as u32, pixels.1 as u32)));
                }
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
                let handles = if playing { None } else { view.update(cx, |this, _| this.staged(shown)).ok().flatten().map(|s| (outline(&s, shown), s.handles)) };
                if let Some((o, kind)) = &handles {
                    if *kind == Handles::Frame {
                        paint_around(o, to, whole, window);
                    }
                    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| paint_outline(o, to, bounds, accent, window));
                    let mouse = window.mouse_position();
                    let from = (f64::from(mouse.x - whole.origin.x), f64::from(mouse.y - whole.origin.y));
                    let near = |p: (f64, f64)| (p.0 - from.0).hypot(p.1 - from.1) <= f64::from(REACH);
                    if o.turn.is_some_and(near) || o.ends.is_some_and(|e| e.into_iter().any(near)) {
                        window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                    } else if o.ends.is_some() {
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
                    .bg(hsla(c::DEEP))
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
                                .child(icon(if error.is_some() { i::WARNING } else { i::CLAPPERBOARD }, 36.0, c::TEXT_DIM))
                                .child(match error {
                                    Some(e) => tr(v::PreviewFailed).replace("{0}", &e),
                                    None => tr(v::StageEmpty).to_owned(),
                                })
                                .when(empty, |d| d.child(sharex_ui::focus::tab_stop(sharex_photo_editor_ui::controls::button("ve-stage-import", tr(v::ImportMedia), None), true, p).on_click(cx.listener(|this, _, w, cx| this.browse_media(w, cx))))),
                        )
                    }),
            )
            .child(self.transport(cx))
    }

    fn transport(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let any = !self.project().is_empty();
        let playing = self.player.is_playing();
        let volume = self.volume();
        let clock = |time: Time, color: Rgba8| div().text_color(hsla(color)).child(format_time(time));
        div()
            .flex_none()
            .h(px(crate::chrome::TRANSPORT_HEIGHT))
            .px(px(10.0))
            .flex()
            .items_center()
            .bg(hsla(c::CHROME))
            .child(div().flex_1().flex().items_center().gap(px(6.0)).child(clock(self.player.position(), c::WHITE).text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD)).child(div().text_color(hsla(c::TEXT_DISABLED)).child("/")).child(clock(self.project().duration(), c::TEXT_DIM)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(tool_button("ve-start", i::ARROW_LEFT_TO_LINE, tr(v::GoToStart), any, false, cx.listener(|this, _, _, cx| this.seek(Time::ZERO, cx))))
                    .child(tool_button("ve-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame), any, false, cx.listener(|this, _, _, cx| this.step(-1, cx))))
                    .child(tool_button("ve-play", if playing { i::PAUSE } else { i::PLAY }, play_tip(playing), any, false, cx.listener(|this, _, _, cx| this.toggle_play(cx))).size(36.0, 28.0).icon_size(20.0))
                    .child(tool_button("ve-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame), any, false, cx.listener(|this, _, _, cx| this.step(1, cx))))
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
                    .child(tool_button("ve-mute", if volume > 0.0 { i::VOLUME } else { i::MUTE }, tr(if volume > 0.0 { t::VideoPlayer_Mute } else { t::VideoPlayer_Unmute }), true, false, cx.listener(|this, _, _, cx| this.toggle_mute(cx))))
                    .child(Slider::new("ve-volume", volume, 0.0, 1.0).compact().step(0.01).small_change(0.05).large_change(0.2).width(84.0).name(tr(v::PreviewVolume)).on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, v: f32, _, cx| this.set_volume(v, false, cx)))),
            )
    }
}

/// Darkens what the frame of a zoom leaves out.
fn paint_around(o: &Outline, to: impl Fn((f64, f64)) -> Point<Pixels>, whole: Bounds<Pixels>, window: &mut Window) {
    let (a, z) = (to(o.corners[0]), to(o.corners[2]));
    let shade = hsla(Rgba8::argb(0x80000000));
    for b in [
        Bounds::from_corners(whole.origin, point(whole.right(), a.y)),
        Bounds::from_corners(point(whole.left(), z.y), whole.bottom_right()),
        Bounds::from_corners(point(whole.left(), a.y), point(a.x, z.y)),
        Bounds::from_corners(point(z.x, a.y), point(whole.right(), z.y)),
    ] {
        window.paint_quad(gpui::fill(b, shade));
    }
}

/// Handles at the edge of `stage` are drawn whole, inside it.
fn paint_outline(o: &Outline, to: impl Fn((f64, f64)) -> Point<Pixels>, stage: Bounds<Pixels>, accent: Rgba8, window: &mut Window) {
    let stroke = |points: &[(f64, f64)], width: f32, color: Rgba8, window: &mut Window| {
        let mut path = gpui::PathBuilder::stroke(px(width));
        path.move_to(to(points[0]));
        points[1..].iter().for_each(|&p| path.line_to(to(p)));
        if let Ok(path) = path.build() {
            window.paint_path(path, hsla(color));
        }
    };
    let c = o.corners;
    let top = ((c[0].0 + c[1].0) / 2.0, (c[0].1 + c[1].1) / 2.0);
    // A dark line under the bright one shows on any picture. A line shows itself.
    if o.ends.is_none() {
        for (width, color) in [(3.0, Rgba8::argb(0x80000000)), (1.5, accent)] {
            stroke(&[c[0], c[1], c[2], c[3], c[0]], width, color, window);
            if let Some(turn) = o.turn {
                stroke(&[top, turn], width, color, window);
            }
        }
    }
    let grips: Vec<_> = match o.ends {
        Some(ends) => ends.map(|e| (e, HANDLE)).to_vec(),
        None => c.iter().map(|&c| (c, 2.0)).chain(o.turn.map(|t| (t, HANDLE))).collect(),
    };
    for (at, radius) in grips {
        let mut middle = to(at);
        if stage.dilate(px(1.0)).contains(&middle) {
            middle.x = middle.x.max(stage.left() + px(HANDLE)).min(stage.right() - px(HANDLE));
            middle.y = middle.y.max(stage.top() + px(HANDLE)).min(stage.bottom() - px(HANDLE));
        }
        let b = Bounds::new(middle - point(px(HANDLE), px(HANDLE)), size(px(HANDLE * 2.0), px(HANDLE * 2.0)));
        window.paint_quad(gpui::quad(b, Corners::all(px(radius)), gpui::white(), Edges::all(px(1.5)), hsla(accent), gpui::BorderStyle::Solid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_clip_catches_on_the_middle() {
        let b = Placement { x: 0.2, ..Default::default() };
        let (p, caught) = moved(&b, 0.005, 0.3, (1000.0, 500.0));
        assert_eq!((p.x, p.y, caught), (0.0, 0.3, (true, false)));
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
    fn the_other_end_of_a_line_stays() {
        let other = (120.0, 80.0);
        for tip in [true, false] {
            // All the way round, also where the turn catches, and nearer than the line can be short.
            for (n, reach) in (0..720).flat_map(|n| [(n, 300.0), (n, 4.0)]) {
                let (sin, cos) = (f64::from(n) / 2.0).to_radians().sin_cos();
                let at = (other.0 + cos * reach, other.1 + sin * reach);
                let (center, length, rotation) = stretched(other, at, tip, 20.0);
                let s = Staged { clip: Id(1), handles: Handles::Line, placement: Placement::default(), center, size: (length, 10.0), unit: 1.0, rotation, view: 1.0 };
                let ends = outline(&s, (640.0, 360.0)).ends.unwrap();
                let (stays, follows) = if tip { (ends[0], ends[1]) } else { (ends[1], ends[0]) };
                assert!((stays.0 - other.0).hypot(stays.1 - other.1) < 1e-9, "{n}: {stays:?}");
                // The dragged end is under the pointer, but for the catch.
                let off = (follows.0 - at.0).hypot(follows.1 - at.1);
                assert!(reach < 20.0 || off < if rotation % 90.0 == 0.0 { 16.0 } else { 1e-9 }, "{n}: off by {off}");
            }
        }
    }

    #[test]
    fn the_turning_handle_stays_on_the_picture() {
        let area = (640.0, 360.0);
        let turn = |size: (f64, f64), center: (f64, f64), rotation: f64| {
            let s = Staged { clip: Id(1), handles: Handles::Picture, placement: Placement::default(), center, size, unit: 1.0, rotation, view: 1.0 };
            outline(&s, area).turn.unwrap()
        };
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
        // Above a small clip, but inside one that fills the picture, at any turn on the same side of its middle.
        assert!(near(turn((100.0, 50.0), (320.0, 180.0), 0.0), (320.0, 155.0 - f64::from(TURN_ARM))));
        assert!(near(turn(area, (320.0, 180.0), 0.0), (320.0, f64::from(TURN_ARM))));
        assert!(near(turn((360.0, 640.0), (320.0, 180.0), 90.0), (640.0 - f64::from(TURN_ARM), 180.0)));
        // A flat clip at the top keeps it off its middle.
        assert!(near(turn((100.0, 20.0), (320.0, 10.0), 0.0), (320.0, 4.0 + 2.0)));
    }

    #[test]
    fn the_outline_turns_with_the_clip() {
        let s = Staged { clip: Id(1), handles: Handles::Picture, placement: Placement::default(), center: (200.0, 100.0), size: (200.0, 100.0), unit: 1.0, rotation: 90.0, view: 1.0 };
        let o = outline(&s, (400.0, 300.0));
        // 200 x 100 around (200, 100), a quarter turn: 100 x 200.
        assert!((o.corners[0].0 - 250.0).abs() < 1e-9 && o.corners[0].1.abs() < 1e-9);
        assert!((o.turn.unwrap().0 - (250.0 + f64::from(TURN_ARM))).abs() < 1e-9);
        // A line has its ends to drag, and no turn: dragging an end turns it.
        let o = outline(&Staged { handles: Handles::Line, ..s }, (400.0, 300.0));
        assert!(o.turn.is_none() && (o.ends.unwrap()[1].1 - 200.0).abs() < 1e-9);
    }
}
