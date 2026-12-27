//! The ruler and the tracks with their waveforms, what the mouse does on them, and under them a strip that shows the whole
//! project at once.

use crate::layout::{self, Hit, Part, View, HANDLE_TOP, HEAD_WIDTH, HEIGHTS, NAME_HEIGHT, OVERVIEW_HEIGHT, RULER_HEIGHT, USUAL_HEIGHT};
use crate::window::AudioEditorWindow;
use gpui::{
    canvas, div, point, px, size, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Edges, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, RenderImage, ScrollEvent, Styled, Window,
};
use sharex_audio_editor::edit::{Edge, Selection};
use sharex_audio_editor::engine;
use sharex_audio_editor::library::Sound;
use sharex_audio_editor::model::{Clip, Id, Project};
use sharex_audio_editor::time::{format_time, Time};
use sharex_audio_editor::waveform::{self, Colors};
use sharex_media_ui::timeline::{paint_playhead, text, TracksScroll, LANE, RULER};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::{hsla, scroll_bar};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// The bar and the waveform of each colour a track can have.
const TRACK_COLORS: [(u32, u32); 8] = [
    (0x2F6FA8, 0x7CC4F5),
    (0x22807A, 0x63DCCF),
    (0x6A54AE, 0xB3A0F5),
    (0xA8602A, 0xF5B37C),
    (0x3F7F3C, 0x93DC8A),
    (0xA6457A, 0xF59AC8),
    (0x8F7A22, 0xE8D068),
    (0x56677A, 0xB4C4D6),
];
/// Where sound is too loud, and what is recorded.
pub const RED: Rgba8 = Rgba8::rgb(0xE5484D);

/// The colour of a track's bars.
pub fn track_color(color: u8) -> Rgba8 {
    Rgba8::rgb(TRACK_COLORS[usize::from(color) % TRACK_COLORS.len()].0)
}

/// The colour of a track's waveforms.
pub fn wave_color(color: u8) -> Rgba8 {
    Rgba8::rgb(TRACK_COLORS[usize::from(color) % TRACK_COLORS.len()].1)
}

/// `a` with `part` of `b` in it.
fn mix(a: Rgba8, b: Rgba8, part: f32) -> Rgba8 {
    let of = |a: u8, b: u8| (f32::from(a) * (1.0 - part) + f32::from(b) * part).round() as u8;
    Rgba8 { r: of(a.r, b.r), g: of(a.g, b.g), b: of(a.b, b.b), a: 255 }
}

/// The most that a track takes of the room there is by itself.
const LARGEST_HEIGHT: f32 = 200.0;

/// What is dragged.
#[derive(Clone, Debug)]
pub enum Drag {
    Playhead,
    /// The window on the overview, held this far from its left end.
    Overview { hold: f32 },
    /// A marker, held this far after its place.
    Marker { id: Id, hold: Time, from: Point<Pixels>, moving: bool },
    /// A part of the time is selected, from `anchor` on. Until it moves it is a click, on `clip` if there is one.
    Range { anchor: Time, row: usize, from: Point<Pixels>, moving: bool, clip: Option<Id> },
    /// The selected clips, held at `clip` and the time `at`.
    Clips { clip: Id, row: usize, at: Time, from: Point<Pixels>, moving: bool },
    Edge { clip: Id, edge: Edge, from: Point<Pixels>, moving: bool },
    Fade { clip: Id, edge: Edge },
}

/// A clip's waveform as it was last drawn, and what it was drawn from.
struct Wave {
    clip: Clip,
    view: waveform::View,
    color: u8,
    frames: i64,
    image: Arc<RenderImage>,
}

pub struct Timeline {
    pub view: View,
    /// How high a track is.
    pub height: f32,
    /// The user said how high.
    sized: bool,
    pub snapping: bool,
    /// Where the tracks were last drawn.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub scroll: TracksScroll,
    /// Shows all of the project as soon as the width is known.
    pub fit_next: bool,
    pub drag: Option<Drag>,
    /// What the pointer is over.
    pub hover: Option<Hit>,
    /// The time a dragged edge caught on.
    pub caught: Option<Time>,
    /// The overview's place.
    pub overview: Rc<Cell<Bounds<Pixels>>>,
    waves: RefCell<HashMap<Id, Wave>>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            view: View { most: layout::NEAREST, ..View::default() },
            height: USUAL_HEIGHT,
            sized: false,
            snapping: true,
            bounds: Default::default(),
            scroll: Default::default(),
            fit_next: true,
            drag: None,
            hover: None,
            caught: None,
            overview: Default::default(),
            waves: Default::default(),
        }
    }
}

impl Timeline {
    /// Whether a part of the time is being selected.
    pub fn is_selecting(&self) -> bool {
        matches!(self.drag, Some(Drag::Range { .. }))
    }
}

impl AudioEditorWindow {
    // The view.

    /// How long what is shown is: the project, and a recording that goes on past it.
    pub(crate) fn shown_duration(&self) -> Time {
        self.project().duration().max(self.recording_end())
    }

    fn width(&self) -> f32 {
        f32::from(self.timeline.bounds.get().size.width)
    }

    /// Zooms around the playhead when it can be seen, else around the middle.
    pub(crate) fn zoom_timeline(&mut self, factor: f64, cx: &mut Context<Self>) {
        let (x, width) = (self.timeline.view.x(self.player.position()), self.width());
        self.timeline.view.zoom_at(factor, if (0.0..=width).contains(&x) { x } else { width / 2.0 });
        cx.notify();
    }

    pub(crate) fn fit_timeline(&mut self, cx: &mut Context<Self>) {
        let (duration, width) = (self.shown_duration(), self.width());
        self.timeline.view.fit(duration, width.max(100.0));
        cx.notify();
    }

    /// The time that is selected: the range, or from the first of the selected clips to the last.
    fn selected_time(&self) -> Option<(Time, Time)> {
        let clips = || self.selection.clips().iter().filter_map(|&c| self.project().clip(c));
        self.selection.range().or_else(|| Some((clips().map(|c| c.start).min()?, clips().map(Clip::end).max()?)))
    }

    pub(crate) fn zoom_to_selection(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.selected_time() else { return };
        let width = self.width().max(100.0);
        self.timeline.view.fit(to - from, width);
        // Shorter than a second, which is as far as fitting goes.
        let seconds = (to - from).seconds().max(1e-5);
        self.timeline.view.zoom = (f64::from(width - 40.0) / seconds).min(layout::NEAREST);
        self.timeline.view.scroll = (from.seconds() * self.timeline.view.zoom - 20.0).max(0.0);
        cx.notify();
    }

    pub(crate) fn toggle_snapping(&mut self, cx: &mut Context<Self>) {
        self.timeline.snapping = !self.timeline.snapping;
        cx.notify();
    }

    pub(crate) fn scale_tracks(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.timeline.sized = true;
        self.timeline.height = (self.timeline.height * factor).round().clamp(HEIGHTS.0, HEIGHTS.1);
        cx.notify();
    }

    /// Puts the view where it can be.
    fn settle_view(&mut self) {
        let rows = self.project().tracks.len() + usize::from(self.recording.is_some());
        let room = f32::from(self.timeline.bounds.get().size.height);
        if !self.timeline.sized && rows > 0 && room > 0.0 && self.timeline.drag.is_none() {
            // A few tracks share the room there is: a larger waveform says more.
            self.timeline.height = ((room - layout::top(0, 0.0)) / rows as f32 - layout::GAP).floor().clamp(USUAL_HEIGHT, LARGEST_HEIGHT);
        }
        let (duration, content) = (self.shown_duration(), layout::content_height(rows, self.timeline.height));
        let now = if self.recording.is_some() { Some(self.recording_end()) } else { self.player.is_playing().then(|| self.player.position()) };
        let timeline = &mut self.timeline;
        let known = timeline.bounds.get().size;
        let (width, height) = (f32::from(known.width), f32::from(known.height));
        if timeline.fit_next && width > 0.0 && duration > Time::ZERO {
            timeline.fit_next = false;
            timeline.view.fit(duration, width);
        }
        if let Some(now) = now.filter(|_| timeline.drag.is_none()) {
            timeline.view.follow(now, width);
        }
        if let Some(top) = timeline.scroll.asked.take() {
            timeline.view.scroll_y = top;
        }
        timeline.view.clamp(duration, (width, height), content);
        timeline.scroll.top.set(timeline.view.scroll_y);
        timeline.scroll.content_height.set(content);
    }

    // The mouse.

    /// A place on the tracks, from their corner under the ruler.
    fn on_tracks(&self, at: Point<Pixels>) -> (f32, f32) {
        let o = self.timeline.bounds.get().origin;
        (f32::from(at.x - o.x), f32::from(at.y - o.y))
    }

    pub(crate) fn hit(&self, x: f32, y: f32) -> Hit {
        layout::hit(self.project(), &self.timeline.view, self.timeline.height, x, y)
    }

    /// The time at `x`, caught on what is near it when that is wanted.
    fn time_at(&mut self, x: f32, playhead: bool, except: &[Id]) -> Time {
        let time = self.timeline.view.time(x).max(Time::ZERO);
        let playhead = playhead.then(|| self.player.position());
        let caught = if self.timeline.snapping { layout::snap(self.project(), &self.timeline.view, playhead, except, &[time]) } else { None };
        self.timeline.caught = caught.map(|(_, to)| to);
        self.project().snap(self.timeline.caught.unwrap_or(time))
    }

    /// The marker whose flag is at `x` of the ruler.
    pub(crate) fn marker_at(&self, x: f32) -> Option<Id> {
        self.project().markers.iter().rev().find(|m| (-5.0..14.0).contains(&(x - self.timeline.view.x(m.time)))).map(|m| m.id)
    }

    fn timeline_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_none() {
            window.focus(&self.focus.clone(), cx);
        }
        let (x, y) = self.on_tracks(e.position);
        if y < 0.0 {
            let marker = self.marker_at(x).filter(|_| y > -RULER_HEIGHT).and_then(|id| self.project().markers.iter().find(|m| m.id == id));
            let Some(marker) = marker else {
                self.timeline.drag = Some(Drag::Playhead);
                return self.timeline_move(e.position, cx);
            };
            self.timeline.drag = Some(Drag::Marker { id: marker.id, hold: self.timeline.view.time(x) - marker.time, from: e.position, moving: false });
            return cx.notify();
        }
        let hit = self.hit(x, y);
        let row = layout::nearest_track(y + self.timeline.view.scroll_y, self.timeline.height, self.project().tracks.len());
        if let Hit::Track(t) | Hit::Clip { track: t, .. } = hit {
            self.track = Some(self.project().tracks[t].id);
        }
        let toggle = sharex_ui::keys::ctrl_held(&e.modifiers);
        self.timeline.drag = match hit {
            // Only the selection changes.
            Hit::Clip { clip, .. } if toggle => {
                let mut clips = self.selection.clips().to_vec();
                match clips.iter().position(|&c| c == clip) {
                    Some(i) => drop(clips.remove(i)),
                    None => clips.push(clip),
                }
                self.select(if clips.is_empty() { Selection::None } else { Selection::Clips(clips) }, cx);
                None
            }
            Hit::Clip { clip, part, .. } if !matches!(part, Part::Body) => {
                if !self.selection.clips().contains(&clip) {
                    self.select(Selection::Clips(vec![clip]), cx);
                }
                Some(match part {
                    Part::Edge(edge) => Drag::Edge { clip, edge, from: e.position, moving: false },
                    Part::Fade(edge) => Drag::Fade { clip, edge },
                    _ => Drag::Clips { clip, row, at: self.timeline.view.time(x), from: e.position, moving: false },
                })
            }
            // Twice on a waveform selects all of its time.
            Hit::Clip { clip, track, .. } if e.click_count == 2 => {
                if let Some(c) = self.project().clip(clip) {
                    let range = Selection::Range { from: c.start, to: c.end(), tracks: vec![self.project().tracks[track].id] };
                    self.select(range, cx);
                }
                None
            }
            _ if self.project().tracks.is_empty() => Some(Drag::Playhead),
            _ => {
                // With Shift, or at an end of the selected range, that is what changes.
                let anchor = match self.selection.range() {
                    Some((from, to)) => {
                        let far = |t: Time| (self.timeline.view.x(t) - x).abs();
                        let nearer = if far(from) < far(to) { (from, to) } else { (to, from) };
                        (e.modifiers.shift || far(nearer.0) < 5.0).then_some(nearer.1)
                    }
                    None => e.modifiers.shift.then(|| self.player.position()),
                };
                let clip = if let Hit::Clip { clip, .. } = hit { Some(clip) } else { None };
                let extends = anchor.is_some();
                let row = match (&self.selection, extends) {
                    (Selection::Range { tracks, .. }, true) => self.project().tracks.iter().position(|t| tracks.contains(&t.id)).unwrap_or(row),
                    _ => row,
                };
                let anchor = anchor.unwrap_or_else(|| self.time_at(x, true, &[]));
                self.timeline.caught = None;
                Some(Drag::Range { anchor, row, from: e.position, moving: extends, clip })
            }
        };
        if matches!(self.timeline.drag, Some(Drag::Range { moving: true, .. })) {
            self.timeline_move(e.position, cx);
        }
        cx.notify();
    }

    fn timeline_move(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.on_tracks(at);
        let still = |from: Point<Pixels>| layout::is_click(f64::from(at.x - from.x), f64::from(at.y - from.y));
        let row = layout::nearest_track(y + self.timeline.view.scroll_y, self.timeline.height, self.project().tracks.len());
        // A drag to the side goes on past it.
        let width = self.width();
        if !matches!(self.timeline.drag, None | Some(Drag::Overview { .. })) && width > 0.0 && (x < 0.0 || x > width) {
            self.timeline.view.scroll = (self.timeline.view.scroll + f64::from(if x < 0.0 { x } else { x - width }) * 0.5).max(0.0);
        }
        match self.timeline.drag.clone() {
            None => return,
            Some(Drag::Playhead) => {
                let time = self.time_at(x, false, &[]);
                self.seek(time, cx);
            }
            Some(Drag::Overview { hold }) => {
                let o = self.timeline.overview.get();
                let part = f64::from((f32::from(at.x - o.origin.x) - hold) / f32::from(o.size.width).max(1.0));
                self.timeline.view.scroll = part * self.overview_seconds() * self.timeline.view.zoom;
            }
            Some(Drag::Marker { id, hold, from, moving }) => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Marker { id, hold, from, moving: true });
                let view = self.timeline.view;
                let time = self.time_at(view.x(view.time(x) - hold), true, &[id]);
                self.edit_open("marker", cx, |p| p.move_marker(id, time));
            }
            Some(Drag::Range { anchor, row: first, from, moving, clip }) => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Range { anchor, row: first, from, moving: true, clip });
                let time = self.time_at(x, true, &[]);
                // An undo by the keys meanwhile can have taken the track it began on.
                let tracks: Vec<Id> = self.project().tracks.iter().take(first.max(row) + 1).skip(first.min(row)).map(|t| t.id).collect();
                let range = Selection::Range { from: anchor.min(time), to: anchor.max(time), tracks };
                self.select(if anchor == time || self.project().tracks.is_empty() { Selection::None } else { range }, cx);
            }
            Some(Drag::Clips { clip, row: first, at: held, from, moving }) => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Clips { clip, row: first, at: held, from, moving: true });
                self.move_dragged(at, held, first, cx);
            }
            Some(Drag::Edge { clip, edge, from, moving }) => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Edge { clip, edge, from, moving: true });
                let time = self.time_at(x, true, &[clip]);
                // Every move starts over from the project before the drag, so it can go back and forth.
                let before = self.history.before_open("trim").clone();
                self.edit_open("trim", cx, |p| {
                    *p = (*before).clone();
                    p.trim(clip, edge, time);
                });
            }
            Some(Drag::Fade { clip, edge }) => {
                let time = self.time_at(x, true, &[]);
                self.edit_open("fade", cx, |p| {
                    let Some(c) = p.clip_mut(clip) else { return };
                    // The two fades share the clip.
                    match edge {
                        Edge::Start => c.fade_in = (time - c.start).clamp(Time::ZERO, c.length - c.fade_out),
                        Edge::End => c.fade_out = (c.end() - time).clamp(Time::ZERO, c.length - c.fade_in),
                    }
                });
            }
        }
        cx.notify();
    }

    /// Moves the selected clips from where they were held, at the time `held` on track `row`, to the pointer.
    fn move_dragged(&mut self, at: Point<Pixels>, held: Time, row: usize, cx: &mut Context<Self>) {
        let before = self.history.before_open("move").clone();
        let clips = self.selection.clips().to_vec();
        let (x, y) = self.on_tracks(at);
        // By the times, as the view may have scrolled since.
        let mut by = self.timeline.view.time(x) - held;
        let edges: Vec<Time> = clips.iter().filter_map(|&c| before.clip(c)).flat_map(|c| [c.start + by, c.end() + by]).collect();
        let caught = if self.timeline.snapping { layout::snap(&before, &self.timeline.view, Some(self.player.position()), &clips, &edges) } else { None };
        self.timeline.caught = caught.map(|(_, to)| to);
        by += caught.map_or(Time::ZERO, |(by, _)| by);
        // One below the last track is a new one.
        let to = layout::nearest_track(y + self.timeline.view.scroll_y, self.timeline.height, before.tracks.len() + 1);
        self.edit_open("move", cx, |p| {
            *p = (*before).clone();
            p.move_clips(&clips, by, to as isize - row as isize);
        });
    }

    fn timeline_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.timeline.drag.take() else { return };
        self.timeline.caught = None;
        match drag {
            // A click: the playhead goes there, and what is there is selected.
            Drag::Range { moving: false, from, clip, .. } => {
                let (x, _) = self.on_tracks(from);
                self.select(clip.map_or(Selection::None, |c| Selection::Clips(vec![c])), cx);
                let time = self.time_at(x, false, &[]);
                self.timeline.caught = None;
                self.seek(time, cx);
            }
            Drag::Range { .. } => {
                self.sync_range();
                if let Some((from, _)) = self.selection.range()
                    && !self.player.is_playing()
                {
                    self.seek(from, cx);
                }
            }
            // A click on a marker's flag takes the playhead to it.
            Drag::Marker { moving: false, id, .. } => {
                if let Some(time) = self.project().markers.iter().find(|m| m.id == id).map(|m| m.time) {
                    self.seek(time, cx);
                }
            }
            Drag::Clips { moving: false, clip, .. } | Drag::Edge { moving: false, clip, .. } => self.select(Selection::Clips(vec![clip]), cx),
            Drag::Clips { .. } | Drag::Edge { .. } | Drag::Fade { .. } | Drag::Marker { .. } => self.finish_edit(cx),
            Drag::Playhead | Drag::Overview { .. } => {}
        }
        cx.notify();
    }

    fn timeline_wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (dx, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
        let (x, _) = self.on_tracks(e.position);
        // Over the tracks' heads and the scroll bar the wheel goes through the tracks.
        let place = self.timeline.scroll.place.get();
        let on_bar = self.timeline.scroll.content_height.get() > f32::from(place.size.height) && e.position.x >= place.right() - px(scroll_bar::SIZE);
        if sharex_ui::keys::ctrl_held(&e.modifiers) {
            self.timeline.view.zoom_at(1.25f64.powf(dy), x.max(0.0));
        } else if e.modifiers.alt {
            self.scale_tracks(1.15f32.powf(dy as f32), cx);
        } else if e.modifiers.shift || x < 0.0 || on_bar {
            self.timeline.view.scroll_y -= dy as f32 * 60.0;
        } else {
            self.timeline.view.scroll -= (dx + dy) * 90.0;
        }
        cx.notify();
    }

    fn timeline_hover(&mut self, over: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hover = over.map(|at| self.on_tracks(at)).filter(|at| at.1 >= 0.0).map(|(x, y)| self.hit(x, y));
        if self.timeline.hover != hover {
            self.timeline.hover = hover;
            cx.notify();
        }
    }

    // Drawing.

    /// The heads, the ruler, the tracks and the strip under them.
    pub(crate) fn render_tracks(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        use gpui::InteractiveElement as _;
        use sharex_ui::scroll_bar::ScrollBarExt as _;
        self.settle_view();
        let empty = self.project().tracks.is_empty() && self.recording.is_none();
        let heads = self.render_heads(p, window, cx);
        let scroll = self.timeline.scroll.clone();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(c::DEEP))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.timeline_wheel(e, cx)))
                    .child(heads)
                    .child(div().id("ae-tracks").flex_1().min_w_0().relative().overflow_hidden().child(self.surface(p, cx)).vertical_scroll_bar(&scroll, cx))
                    .children(empty.then(|| self.start_screen(p, cx))),
            )
            .child(self.overview(p, cx))
    }

    fn surface(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity().downgrade();
        let (bounds_cell, scroll_place) = (self.timeline.bounds.clone(), self.timeline.scroll.place.clone());
        let bar_room = px(scroll_bar::reserved_width(&self.timeline.scroll, cx));
        let (resized, p) = (entity.clone(), p.clone());
        canvas(
            // The scroll bar is laid out after this, and goes by the places set here.
            move |bounds: Bounds<Pixels>, window, _| {
                let tracks = Bounds::new(point(bounds.origin.x, bounds.origin.y + px(RULER_HEIGHT)), size(bounds.size.width, (bounds.size.height - px(RULER_HEIGHT)).max(px(0.0))));
                scroll_place.set(Bounds::new(tracks.origin, size(tracks.size.width + bar_room, tracks.size.height)));
                if bounds_cell.replace(tracks).size != tracks.size {
                    // The view was laid out for another size.
                    window.on_next_frame(move |_, cx| drop(resized.update(cx, |_, cx| cx.notify())));
                }
                (window.insert_hitbox(bounds, HitboxBehavior::Normal), tracks)
            },
            move |bounds: Bounds<Pixels>, (hitbox, tracks), window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| this.paint_surface(bounds, tracks, &p, window, cx));
                    if let Some(cursor) = this.cursor() {
                        window.set_cursor_style(cursor, &hitbox);
                    }
                });
                let (down, drag, up, exit) = (entity.clone(), entity.clone(), entity.clone(), entity.clone());
                let over = hitbox.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = exit.update(cx, |this, cx| this.timeline_hover(None, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    let _ = down.update(cx, |this, cx| match e.button {
                        MouseButton::Left => this.timeline_down(e, window, cx),
                        MouseButton::Right => this.timeline_menu(e, window, cx),
                        _ => {}
                    });
                    cx.stop_propagation();
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let free = over.is_hovered(window) && e.pressed_button.is_none();
                    let _ = drag.update(cx, |this, cx| {
                        if this.timeline.drag.is_some() {
                            if e.pressed_button == Some(MouseButton::Left) { this.timeline_move(e.position, cx) } else { this.timeline_up(cx) }
                        } else {
                            this.timeline_hover(free.then_some(e.position), cx);
                        }
                    });
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = up.update(cx, |this, cx| this.timeline_up(cx));
                    }
                });
            },
        )
        .size_full()
    }

    /// The pointer's look, which says what a press there does.
    fn cursor(&self) -> Option<CursorStyle> {
        match (&self.timeline.drag, self.timeline.hover) {
            (Some(Drag::Edge { .. } | Drag::Fade { .. }), _) => Some(CursorStyle::ResizeLeftRight),
            (Some(Drag::Clips { .. }), _) => Some(CursorStyle::ClosedHand),
            (Some(Drag::Range { .. }), _) => Some(CursorStyle::IBeam),
            (Some(_), _) => None,
            (None, Some(Hit::Clip { part, .. })) => Some(match part {
                Part::Name => CursorStyle::OpenHand,
                Part::Body => CursorStyle::IBeam,
                Part::Edge(_) | Part::Fade(_) => CursorStyle::ResizeLeftRight,
            }),
            (None, Some(Hit::Track(_))) => Some(CursorStyle::IBeam),
            (None, _) => None,
        }
    }

    fn paint_surface(&self, bounds: Bounds<Pixels>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let (view, height) = (self.timeline.view, self.timeline.height);
        let project = self.project();
        self.paint_ruler(bounds, tracks.origin.x, p, window, cx);
        let row = |index: usize| Bounds::new(point(tracks.origin.x, tracks.origin.y + px(layout::top(index, height) - view.scroll_y)), size(tracks.size.width, px(height)));
        let mut drawn = Vec::new();
        window.with_content_mask(Some(gpui::ContentMask { bounds: tracks }), |window| {
            for (index, track) in project.tracks.iter().enumerate() {
                let lane = row(index);
                if lane.bottom() < tracks.top() || lane.top() > tracks.bottom() {
                    continue;
                }
                window.paint_quad(gpui::fill(lane, hsla(if self.track == Some(track.id) { c::RULER_CORNER.with_alpha(0xFF) } else { LANE })));
                let quiet = !project.is_heard(track);
                for clip in &track.clips {
                    let (from, to) = (view.x(clip.start), view.x(clip.end()));
                    if to < 0.0 || from > f32::from(tracks.size.width) {
                        continue;
                    }
                    let place = Bounds::new(point(tracks.origin.x + px(from), lane.origin.y), size(px((to - from - 1.0).max(2.0)), px(height)));
                    self.paint_clip(clip, track.color, quiet, place, tracks, p, window, cx);
                    drawn.push(clip.id);
                }
            }
            self.paint_recording(row(project.tracks.len()), tracks, window, cx);
            if let Selection::Range { from, to, tracks: on } = &self.selection {
                let (x, to) = (view.x(*from), view.x(*to));
                for (index, _) in project.tracks.iter().enumerate().filter(|(_, t)| on.contains(&t.id)) {
                    let place = Bounds::new(point(tracks.origin.x + px(x), row(index).origin.y), size(px((to - x).max(1.0)), px(height)));
                    window.paint_quad(gpui::quad(place, Corners::default(), hsla(c::WHITE.with_alpha(0x2C)), Edges { left: px(1.0), right: px(1.0), ..Default::default() }, hsla(c::WHITE.with_alpha(0xC0)), gpui::BorderStyle::Solid));
                }
            }
        });
        // The waveforms that are not seen any more.
        for (_, wave) in self.timeline.waves.borrow_mut().extract_if(|id, _| !drawn.contains(id)) {
            let _ = window.drop_image(wave.image);
        }
        let line = |time: Time, width: f32, color: Rgba8, from: Pixels, window: &mut Window| {
            let x = tracks.origin.x + px(view.x(time) - width / 2.0);
            window.paint_quad(gpui::fill(Bounds::new(point(x, from), size(px(width), bounds.bottom() - from)), hsla(color)));
        };
        for marker in &project.markers {
            line(marker.time, 1.0, MARKER.with_alpha(0x90), tracks.origin.y, window);
        }
        if let Some(time) = self.timeline.caught {
            line(time, 1.0, p.status_success, bounds.origin.y, window);
        }
        let now = if self.recording.is_some() { self.recording_end() } else { self.player.position() };
        let color = if self.recording.is_some() { RED } else { p.accent_icon };
        line(now, 1.5, color, bounds.origin.y + px(RULER_HEIGHT - 2.0), window);
        paint_playhead(point(tracks.origin.x + px(view.x(now)), bounds.origin.y + px(RULER_HEIGHT)), hsla(color), window);
    }

    fn paint_ruler(&self, bounds: Bounds<Pixels>, left: Pixels, p: &Palette, window: &mut Window, cx: &mut App) {
        let view = self.timeline.view;
        let ruler = Bounds::new(bounds.origin, size(bounds.size.width, px(RULER_HEIGHT)));
        window.paint_quad(gpui::fill(ruler, hsla(RULER)));
        if let Some((from, to)) = self.selection.range() {
            let looping = self.player.is_looping();
            let place = Bounds::new(point(left + px(view.x(from)), ruler.origin.y), size(px(view.x(to) - view.x(from)), ruler.size.height));
            window.paint_quad(gpui::fill(place, hsla(if looping { p.accent_icon.with_alpha(0x60) } else { c::WHITE.with_alpha(0x1C) })));
        }
        let (step, parts) = layout::ruler_step(view.zoom);
        let first = view.time(0.0).max(Time::ZERO).0.div_euclid(step.0);
        let last = view.time(f32::from(bounds.size.width)).0.div_euclid(step.0);
        for n in first..=last {
            let time = Time(n * step.0);
            for part in 0..parts {
                let x = view.x(time + Time(step.0 * part / parts));
                let height = if part == 0 { 9.0 } else { 4.0 };
                let tick = Bounds::new(point(left + px(x), ruler.bottom() - px(height)), size(px(1.0), px(height)));
                window.paint_quad(gpui::fill(tick, hsla(if part == 0 { c::TEXT_DISABLED } else { c::FIELD_BORDER })));
            }
            text(layout::ruler_label(time, step), point(left + px(view.x(time) + 4.0), bounds.origin.y + px(2.0)), 14.0, 10.0, hsla(c::TEXT_DIM), window, cx);
        }
        for marker in &self.project().markers {
            // A flag.
            let (x, y) = (left + px(view.x(marker.time)), ruler.bottom());
            let mut flag = gpui::PathBuilder::fill();
            flag.add_polygon(&[(-0.5, -14.0), (11.0, -14.0), (8.0, -10.0), (11.0, -6.0), (0.5, -6.0), (0.5, 0.0), (-0.5, 0.0)].map(|(dx, dy)| point(x + px(dx), y + px(dy))), true);
            if let Ok(flag) = flag.build() {
                window.paint_path(flag, hsla(MARKER));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_clip(&self, clip: &Clip, color: u8, quiet: bool, place: Bounds<Pixels>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let bar = track_color(color);
        let radius = px(4.0).min(place.size.width / 2.0);
        window.paint_quad(gpui::fill(place, hsla(mix(c::DEEP, bar, 0.30))).corner_radii(Corners::all(radius)));
        let name = Bounds::new(place.origin, size(place.size.width, px(NAME_HEIGHT)));
        window.paint_quad(gpui::fill(name, hsla(bar)).corner_radii(Corners { top_left: radius, top_right: radius, ..Default::default() }));
        let shown = place.intersect(&tracks);
        let body = Bounds::new(point(place.origin.x, place.origin.y + px(NAME_HEIGHT)), size(place.size.width, place.size.height - px(NAME_HEIGHT)));
        window.with_content_mask(Some(gpui::ContentMask { bounds: shown }), |window| {
            let sound = self.project().source(clip.source).map(|s| self.library.get(s, self.project().rate));
            if let Some(sound) = sound {
                self.paint_wave(clip, color, &sound, body, tracks, window);
                if place.size.width > px(28.0) {
                    let broken = sound.error().is_some();
                    let color = if broken { p.status_error } else { Rgba8::argb(0xF0FFFFFF) };
                    let speed = if clip.speed == 1.0 { String::new() } else { format!("{}×  ", sharex_core::locale::decimal(clip.speed, 2)) };
                    // The name stays in sight while its clip runs out on the left.
                    let x = place.origin.x.max(tracks.origin.x) + px(8.0);
                    let words = if broken { sharex_l10n::tr(sharex_l10n::video_editor::MissingFile).to_owned() } else { format!("{speed}{}", self.clip_name(clip)) };
                    text(words, point(x, place.origin.y), NAME_HEIGHT, 11.0, hsla(color), window, cx);
                }
            }
            self.paint_fades(clip, body, window);
            if clip.effects.iter().any(|e| e.on) && place.size.width > px(60.0) {
                paint_sliders(point(shown.right() - px(18.0), place.origin.y + px(4.0)), window);
            }
        });
        if quiet || clip.muted {
            window.paint_quad(gpui::fill(place, hsla(c::DEEP.with_alpha(0xA0))).corner_radii(Corners::all(radius)));
        }
        let selected = self.selection.clips().contains(&clip.id);
        if selected {
            window.paint_quad(gpui::quad(place, Corners::all(radius), gpui::transparent_black(), Edges::all(px(1.5)), hsla(p.accent_icon), gpui::BorderStyle::Solid));
        }
        let near = matches!(self.timeline.hover, Some(Hit::Clip { clip: c, .. }) if c == clip.id) || matches!(self.timeline.drag, Some(Drag::Fade { clip: c, .. }) if c == clip.id);
        if (selected || near) && place.size.width > px(40.0) {
            for (_, x) in layout::fade_handles(clip, &self.timeline.view) {
                let middle = point(tracks.origin.x + px(x), body.origin.y + px(HANDLE_TOP));
                let dot = Bounds::new(point(middle.x - px(4.5), middle.y - px(4.5)), size(px(9.0), px(9.0)));
                window.paint_quad(gpui::quad(dot, Corners::all(px(4.5)), hsla(c::WHITE), Edges::all(px(1.5)), hsla(bar), gpui::BorderStyle::Solid));
            }
        }
    }

    /// How a clip comes in and goes out, as a line over what is quieter.
    fn paint_fades(&self, clip: &Clip, body: Bounds<Pixels>, window: &mut Window) {
        let zoom = self.timeline.view.zoom;
        for (length, coming) in [(clip.fade_in, true), (clip.fade_out, false)] {
            let width = (length.seconds() * zoom) as f32;
            if width < 2.0 {
                continue;
            }
            const POINTS: i64 = 24;
            let at = |n: i64| {
                let x = px(width * n as f32 / POINTS as f32);
                let loud = engine::fade(n * 100, POINTS * 100);
                point(if coming { body.left() + x } else { body.right() - x }, body.bottom() - body.size.height * loud)
            };
            let mut shade = gpui::PathBuilder::fill();
            shade.move_to(point(at(0).x, body.top()));
            (0..=POINTS).for_each(|n| shade.line_to(at(n)));
            shade.close();
            if let Ok(shade) = shade.build() {
                window.paint_path(shade, hsla(c::DEEP.with_alpha(0x80)));
            }
            let mut line = gpui::PathBuilder::stroke(px(1.5));
            line.move_to(at(0));
            (1..=POINTS).for_each(|n| line.line_to(at(n)));
            if let Ok(line) = line.build() {
                window.paint_path(line, hsla(c::WHITE.with_alpha(0xB0)));
            }
        }
    }

    /// The part of a clip's waveform that is in sight, drawn again only when something about it is new.
    fn paint_wave(&self, clip: &Clip, color: u8, sound: &Sound, body: Bounds<Pixels>, tracks: Bounds<Pixels>, window: &mut Window) {
        let shown = body.intersect(&tracks);
        let scale = f64::from(window.scale_factor());
        let pixels = |v: Pixels| (f64::from(f32::from(v)) * scale).round() as usize;
        let (width, height) = (pixels(shown.size.width), pixels(body.size.height));
        if width == 0 || height < 8 {
            return;
        }
        // Counted from the clip's start, so moving it needs no other picture.
        let still = Clip { start: Time::ZERO, ..clip.clone() };
        let from = Time::from_seconds(f64::from(f32::from(shown.left() - body.left())) / self.timeline.view.zoom);
        let view = waveform::View { from, zoom: self.timeline.view.zoom * scale, width, height };
        let frames = sound.frames();
        let place = Bounds::new(point(shown.left(), body.top()), size(shown.size.width, body.size.height));
        let mut waves = self.timeline.waves.borrow_mut();
        let good = waves.get(&clip.id).is_some_and(|w| w.clip == still && w.view == view && w.color == color && w.frames == frames);
        if !good {
            let Some(image) = wave_image(self.project(), &still, sound, view, color) else { return };
            if let Some(old) = waves.insert(clip.id, Wave { clip: still, view, color, frames, image }) {
                let _ = window.drop_image(old.image);
            }
        }
        if let Some(wave) = waves.get(&clip.id) {
            let _ = window.paint_image(place, place, Corners::default(), wave.image.clone(), 0, false);
        }
    }

    /// The seconds the overview spans: the project with a little room.
    fn overview_seconds(&self) -> f64 {
        (self.shown_duration().seconds() * 1.03).max(1.0)
    }

    /// The whole project in a strip, with the part the tracks show framed: drag the frame to go elsewhere.
    fn overview(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (entity, place, p) = (cx.entity().downgrade(), self.timeline.overview.clone(), p.clone());
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                place.set(bounds);
                let Some(this) = entity.upgrade() else { return };
                let this = this.read(cx);
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let seconds = this.overview_seconds();
                let x = |s: f64| (s / seconds) as f32 * width;
                let tracks = &this.project().tracks;
                let line = (height - 6.0) / tracks.len().max(1) as f32;
                for (i, track) in tracks.iter().enumerate() {
                    for clip in &track.clips {
                        let (from, to) = (x(clip.start.seconds()), x(clip.end().seconds()));
                        let b = Bounds::new(point(bounds.origin.x + px(from), bounds.origin.y + px(3.0 + i as f32 * line)), size(px((to - from - 0.5).max(1.0)), px((line - 1.0).max(1.0))));
                        window.paint_quad(gpui::fill(b, hsla(track_color(track.color))));
                    }
                }
                let now = x(this.player.position().seconds());
                window.paint_quad(gpui::fill(Bounds::new(point(bounds.origin.x + px(now - 0.5), bounds.origin.y), size(px(1.0), bounds.size.height)), hsla(p.accent_icon)));
                let view = this.timeline.view;
                let shown = f64::from(this.width()) / view.zoom;
                let (from, to) = (x(view.scroll / view.zoom), x((view.scroll / view.zoom + shown).min(seconds)));
                let frame = Bounds::new(point(bounds.origin.x + px(from), bounds.origin.y + px(1.0)), size(px((to - from).max(10.0)), px(height - 2.0)));
                window.paint_quad(gpui::quad(frame, Corners::all(px(3.0)), hsla(p.text.with_alpha(0x18)), Edges::all(px(1.0)), hsla(p.text.with_alpha(0x70)), gpui::BorderStyle::Solid));
                let down = entity.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    let _ = down.update(cx, |this, cx| {
                        let at = f32::from(e.position.x - bounds.origin.x);
                        // A press beside the frame puts its middle there.
                        let hold = if (from..to).contains(&at) { at - from } else { (to - from) / 2.0 };
                        this.timeline.drag = Some(Drag::Overview { hold });
                        this.timeline_move(e.position, cx);
                    });
                    cx.stop_propagation();
                });
            },
        )
        .size_full();
        div().flex_none().h(px(OVERVIEW_HEIGHT)).bg(hsla(RULER)).scaled_border_t(1.0).border_color(hsla(c::GUTTER)).pl(px(HEAD_WIDTH)).child(surface)
    }

    // A recording that goes on.

    /// What is recorded, on a track of its own under the others, as it comes in.
    fn paint_recording(&self, lane: Bounds<Pixels>, tracks: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some((clip, project, sound)) = self.recorded_so_far() else { return };
        window.paint_quad(gpui::fill(lane, hsla(LANE)));
        let view = self.timeline.view;
        let (from, to) = (view.x(clip.start), view.x(clip.end()));
        if to < 0.0 || from > f32::from(tracks.size.width) {
            return;
        }
        let place = Bounds::new(point(tracks.origin.x + px(from), lane.origin.y), size(px((to - from).max(2.0)), lane.size.height));
        window.paint_quad(gpui::fill(place, hsla(mix(c::DEEP, RED, 0.25))).corner_radii(Corners::all(px(4.0).min(place.size.width / 2.0))));
        let name = Bounds::new(place.origin, size(place.size.width, px(NAME_HEIGHT)));
        window.paint_quad(gpui::fill(name, hsla(RED)).corner_radii(Corners { top_left: px(4.0), top_right: px(4.0), ..Default::default() }));
        if place.size.width > px(60.0) {
            text(format_time(clip.length), point(place.origin.x.max(tracks.origin.x) + px(8.0), place.origin.y), NAME_HEIGHT, 11.0, hsla(c::WHITE), window, cx);
        }
        let body = Bounds::new(point(place.origin.x, place.origin.y + px(NAME_HEIGHT)), size(place.size.width, place.size.height - px(NAME_HEIGHT)));
        let shown = body.intersect(&tracks);
        let scale = f64::from(window.scale_factor());
        let pixels = |v: Pixels| (f64::from(f32::from(v)) * scale).round() as usize;
        let from = view.time(f32::from(shown.left() - tracks.origin.x));
        let view = waveform::View { from, zoom: view.zoom * scale, width: pixels(shown.size.width), height: pixels(body.size.height) };
        if view.width == 0 || view.height < 8 {
            return;
        }
        // It is another one in every frame.
        if let Some(image) = wave_image(&project, &clip, &sound, view, 3) {
            let place = Bounds::new(point(shown.left(), body.top()), size(shown.size.width, body.size.height));
            let _ = window.paint_image(place, place, Corners::default(), image.clone(), 0, false);
            if let Some(old) = self.recording.as_ref().and_then(|r| r.image.replace(Some(image))) {
                let _ = window.drop_image(old);
            }
        }
    }
}

/// The sign of a clip with effects: three small sliders.
fn paint_sliders(at: Point<Pixels>, window: &mut Window) {
    for (n, knob) in [6.0, 2.0, 5.0].into_iter().enumerate() {
        let x = at.x + px(n as f32 * 4.0);
        window.paint_quad(gpui::fill(Bounds::new(point(x, at.y), size(px(1.0), px(10.0))), hsla(c::WHITE.with_alpha(0xB0))));
        window.paint_quad(gpui::fill(Bounds::new(point(x - px(1.0), at.y + px(knob)), size(px(3.0), px(2.0))), hsla(c::WHITE)));
    }
}

const MARKER: Rgba8 = Rgba8::rgb(0xF2C744);

fn wave_image(project: &Project, clip: &Clip, sound: &Sound, view: waveform::View, color: u8) -> Option<Arc<RenderImage>> {
    let bgra = |c: Rgba8| [c.b, c.g, c.r, c.a];
    let wave = wave_color(color);
    let colors = Colors { peak: bgra(wave.with_alpha(0x98)), body: bgra(wave), over: bgra(RED) };
    let pixels = waveform::draw(project, clip, sound, view, colors);
    // The pixels are BGRA already, which is what `RenderImage` takes.
    let image = image::RgbaImage::from_raw(view.width as u32, view.height as u32, pixels)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(image)])))
}
