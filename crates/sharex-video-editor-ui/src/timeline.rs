//! The timeline: a ruler, the tracks with their heads, and under them a strip that shows the whole project at once.

use crate::controls::{tool_button, vsep};
use crate::layout::{self, Hit, View, HEADER_WIDTH, OVERVIEW_HEIGHT, RULER_HEIGHT};
use crate::shelf::DraggedMedia;
use crate::window::VideoEditorWindow;
use gpui::component::scroll::ScrollbarHandle;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Edges, HitboxBehavior, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, ScrollEvent, SharedString, Styled, TextRun, Window,
};
use sharex_icons::{app as i, video_editor as vi};
use sharex_l10n::{helpers as h, image_editor as im, main as mn, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::scroll_bar::{self, ScrollBarExt as _};
use sharex_ui::slider::Slider;
use sharex_ui::border::ScaledBorder;
use sharex_ui::{hsla, Theme};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::{Clip, Content, Id, MediaKind, Project, Track, TrackKind};
use sharex_video_editor::previews::LEVELS;
use sharex_video_editor::scene;
use sharex_video_editor::time::{format_time, Time};
use std::cell::Cell;
use std::rc::Rc;

/// The bar over the tracks with what to do with the clips.
const BAR_HEIGHT: f32 = 32.0;
/// A track under its clips, and the ruler.
const LANE: Rgba8 = Rgba8::rgb(0x2D2D2D);
const RULER: Rgba8 = Rgba8::rgb(0x2C2C2C);
/// The bar at the top of a clip with its name.
const NAME_HEIGHT: f32 = 17.0;
/// Over what a drag cuts off a clip, and the label with how long that is.
const CUT: Rgba8 = Rgba8::argb(0xD0481C20);
const CUT_LABEL: Rgba8 = Rgba8::rgb(0xD92D2D);

#[derive(Clone, Copy, Debug)]
enum Drag {
    Playhead,
    /// A clip, held this far from its start.
    Clip { clip: Id, hold: Time, from: Point<Pixels>, moving: bool },
    /// An end of a clip, to go to `to`. What that cuts off stays on its track until the drag ends, `cut` long.
    Edge { clip: Id, edge: Edge, from: Point<Pixels>, moving: bool, to: Time, cut: Time },
    /// The window on the overview, held this far from its left end.
    Overview { hold: f32 },
}

/// The pointer over the tracks or the ruler, with nothing pressed.
#[derive(Clone, Copy, Debug)]
struct Hover {
    /// Its distance from the tracks' left end.
    x: f32,
    /// Whether the stage shows the picture there: not when it moved while the project played.
    picture: bool,
}

/// The tracks as their scroll bar sees them.
#[derive(Clone, Default)]
pub(crate) struct TracksScroll {
    /// The tracks, with the room kept beside them for a bar that always stays expanded.
    place: Rc<Cell<Bounds<Pixels>>>,
    content_height: Rc<Cell<f32>>,
    /// The view's `scroll_y` as last drawn.
    top: Rc<Cell<f32>>,
    /// Where the bar was moved since. The wheel changes the view itself, so the bar doesn't take its steps for its own.
    asked: Rc<Cell<Option<f32>>>,
}

impl ScrollbarHandle for TracksScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.place.get()
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.0), px(-self.asked.get().unwrap_or(self.top.get())))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.asked.set(Some(-f32::from(offset.y)));
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        size(self.place.get().size.width, px(self.content_height.get()))
    }
}

pub struct Timeline {
    pub view: View,
    pub snapping: bool,
    /// Where the tracks were last drawn.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) scroll: TracksScroll,
    /// Shows all of the project as soon as the width is known.
    pub fit_next: bool,
    drag: Option<Drag>,
    hover: Option<Hover>,
    /// Whether the pointer was in the window when it was last drawn.
    inside: bool,
    /// Where the pointer was last seen: the system also reports a pointer that hasn't moved.
    pointer: Option<Point<Pixels>>,
    /// The time a dragged edge caught on.
    caught: Option<Time>,
    /// The overview's place.
    overview: Rc<Cell<Bounds<Pixels>>>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self { view: View::default(), snapping: true, bounds: Default::default(), scroll: Default::default(), fit_next: true, drag: None, hover: None, inside: false, pointer: None, caught: None, overview: Default::default() }
    }
}

type ClickAction = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// What a clip is, for its colour and icon.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipKind {
    Media(MediaKind),
    /// Text and shapes.
    Drawn,
    /// Regions and zooms.
    Effect,
}

fn clip_kind(project: &Project, track: &Track, clip: &Clip) -> ClipKind {
    match &clip.content {
        // Sound taken from a video looks like sound.
        _ if track.kind == TrackKind::Sound => ClipKind::Media(MediaKind::Audio),
        Content::Media(_) => ClipKind::Media(project.media_of(clip).map_or(MediaKind::Video, |m| m.kind)),
        Content::Text(_) | Content::Shape(_) => ClipKind::Drawn,
        Content::Region(_) | Content::Zoom(_) => ClipKind::Effect,
    }
}

fn clip_color(kind: ClipKind) -> Rgba8 {
    Rgba8::rgb(match kind {
        ClipKind::Media(MediaKind::Video) => 0x2C5876,
        ClipKind::Media(MediaKind::Image) => 0x57477F,
        ClipKind::Media(MediaKind::Audio) => 0x2A6650,
        ClipKind::Drawn => 0x7B5C28,
        ClipKind::Effect => 0x7D3E57,
    })
}

impl VideoEditorWindow {
    /// Mouse positions on the tracks, from their corner under the ruler.
    fn on_tracks(&self, at: Point<Pixels>) -> (f32, f32) {
        let o = self.timeline.bounds.get().origin;
        (f32::from(at.x - o.x), f32::from(at.y - o.y))
    }

    fn timeline_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus.clone(), cx);
        self.timeline.hover = None;
        let (x, y) = self.on_tracks(e.position);
        if y < 0.0 {
            self.timeline.drag = Some(Drag::Playhead);
            return self.timeline_move(e.position, cx);
        }
        let toggle = sharex_ui::keys::ctrl_held(&e.modifiers) || e.modifiers.shift;
        match layout::hit(self.project(), &self.timeline.view, x, y) {
            Hit::Clip { clip, edge } => {
                if toggle {
                    match self.selection.iter().position(|&c| c == clip) {
                        Some(i) => drop(self.selection.remove(i)),
                        None => self.selection.push(clip),
                    }
                } else if !self.selection.contains(&clip) {
                    self.selection = vec![clip];
                }
                if toggle {
                    // Only the selection changes.
                } else if !self.project().is_editable(clip) {
                    // A locked clip can't be dragged, so the press is for the playhead.
                    self.timeline.drag = Some(Drag::Playhead);
                    self.timeline_move(e.position, cx);
                } else {
                    let start = self.project().clip(clip).map_or(Time::ZERO, |c| c.start);
                    let hold = self.timeline.view.time(x) - start;
                    self.timeline.drag = Some(match edge {
                        Some(edge) => Drag::Edge { clip, edge, from: e.position, moving: false, to: Time::ZERO, cut: Time::ZERO },
                        None => Drag::Clip { clip, hold, from: e.position, moving: false },
                    });
                }
            }
            _ => {
                if !toggle {
                    self.selection.clear();
                }
                self.timeline.drag = Some(Drag::Playhead);
                self.timeline_move(e.position, cx);
            }
        }
        cx.notify();
    }

    fn timeline_move(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.on_tracks(at);
        let view = self.timeline.view;
        let snapping = self.timeline.snapping;
        let playhead = self.player.position();
        // A press that moves a little is a click.
        let still = |from: Point<Pixels>| f32::from(at.x - from.x).abs().max(f32::from(at.y - from.y).abs()) < 4.0;
        match self.timeline.drag {
            Some(Drag::Playhead) => self.playhead_to(x, cx),
            Some(Drag::Edge { clip, edge, from, moving, .. }) => {
                if !moving && still(from) {
                    return;
                }
                let time = view.time(x);
                // Every move starts over from the project before the drag, so it can go back and forth.
                let before = self.history.before_open("trim").clone();
                let caught = if snapping { layout::snap(&before, &view, playhead, &[clip], &[time]) } else { None };
                self.timeline.caught = caught.map(|(_, to)| to);
                let to = caught.map_or(time, |(_, to)| to);
                let mut after = (*before).clone();
                after.trim(clip, edge, to);
                let length = |p: &Project| p.clip(clip).map_or(Time::ZERO, |c| c.length);
                let cut = (length(&before) - length(&after)).max(Time::ZERO);
                self.timeline.drag = Some(Drag::Edge { clip, edge, from, moving: true, to, cut });
                // On a packed track the clips would close up under the pointer, so a cut is only shown until the drag ends.
                self.edit_open("trim", cx, |p| *p = if cut > Time::ZERO { (*before).clone() } else { after });
            }
            Some(Drag::Clip { clip, hold, from, moving }) => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Clip { clip, hold, from, moving: true });
                self.move_dragged(clip, view.time(x) - hold, x, y, cx);
            }
            Some(Drag::Overview { hold }) => {
                let o = self.timeline.overview.get();
                let width = f32::from(o.size.width).max(1.0);
                let part = f64::from((f32::from(at.x - o.origin.x) - hold) / width);
                self.timeline.view.scroll = part * overview_seconds(self.project()) * view.zoom;
                cx.notify();
            }
            None => {}
        }
    }

    /// The time a click at a place on the tracks is for. It catches on cuts, as cuts catch on the playhead.
    fn time_at(&self, x: f32) -> Time {
        let view = self.timeline.view;
        let time = view.time(x).max(Time::ZERO);
        let caught = if self.timeline.snapping { layout::snap(self.project(), &view, Time::ZERO, &[], &[time]) } else { None };
        self.project().canvas.rate.snap(caught.map_or(time, |(_, to)| to))
    }

    fn playhead_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let time = self.time_at(x);
        self.seek(time, cx);
    }

    /// The pointer moved over the tracks or the ruler with nothing pressed.
    fn timeline_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let free = self.menu.is_none() && self.export.is_none();
        self.timeline.hover = free.then(|| Hover { x: self.on_tracks(at).0, picture: !self.player.is_playing() });
        cx.notify();
    }

    /// Shows the playhead's picture again, until the pointer moves over the timeline.
    pub(crate) fn end_hover(&mut self, cx: &mut Context<Self>) {
        if self.timeline.hover.take().is_some() {
            cx.notify();
        }
    }

    /// The window is drawn with the pointer outside it, or not. The timeline goes to the window's edges, and Windows sends no
    /// event when the pointer leaves there.
    pub(crate) fn track_leaving(&mut self, outside: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.timeline.inside, !outside) && outside {
            self.pointer_left(cx);
        }
    }

    fn pointer_left(&mut self, cx: &mut Context<Self>) {
        self.timeline.pointer = None;
        self.end_hover(cx);
    }

    /// The time under the pointer, while there is something of the project there.
    pub(crate) fn hover_time(&self) -> Option<Time> {
        let time = self.time_at(self.timeline.hover?.x);
        (!self.project().is_empty() && time <= self.project().duration()).then_some(time)
    }

    /// The time under the pointer when the stage shows its picture instead of the playhead's.
    pub(crate) fn peeked(&self) -> Option<Time> {
        self.timeline.hover.filter(|h| h.picture)?;
        self.hover_time().filter(|_| !self.player.is_playing())
    }

    /// How much the drag going on cuts off `clip`, and at which end.
    fn cut_of(&self, clip: Id) -> Option<(Edge, Time)> {
        match self.timeline.drag {
            Some(Drag::Edge { clip: dragged, edge, cut, .. }) if dragged == clip && cut > Time::ZERO => Some((edge, cut)),
            _ => None,
        }
    }

    fn move_dragged(&mut self, clip: Id, start: Time, x: f32, y: f32, cx: &mut Context<Self>) {
        let (view, snapping, playhead) = (self.timeline.view, self.timeline.snapping, self.player.position());
        let before = self.history.before_open("move").clone();
        let Some(moving) = before.clip(clip).cloned() else { return };
        let kind = before.find(clip).map(|(t, _)| before.tracks[t].kind);
        let hit = layout::hit(&before, &view, x, y);
        let track = match hit {
            Hit::Track(t) => Some(before.tracks[t].id),
            Hit::Clip { clip, .. } => before.find(clip).map(|(t, _)| before.tracks[t].id),
            Hit::Above | Hit::Below => None,
        };
        // Among the clips of a packed track there is nothing to catch on: they make room.
        let packed = track.and_then(|t| before.track(t)).is_some_and(|t| t.packed);
        let caught = if snapping && !packed { layout::snap(&before, &view, playhead, &[clip], &[start, start + moving.length]) } else { None };
        self.timeline.caught = caught.map(|(_, to)| to);
        let start = caught.map_or(start, |(by, _)| start + by);
        self.edit_open("move", cx, |p| {
            *p = (*before).clone();
            let target = track.unwrap_or_else(|| p.add_track(kind.unwrap_or(TrackKind::Visual)));
            p.move_clip(clip, target, start);
        });
    }

    fn timeline_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.timeline.drag.take() else { return };
        self.timeline.caught = None;
        // A click on a clip moves the playhead there, and on one of several selected clips selects it alone.
        if let Drag::Clip { clip, from, moving: false, .. } | Drag::Edge { clip, from, moving: false, .. } = drag {
            self.selection = vec![clip];
            let (x, _) = self.on_tracks(from);
            self.playhead_to(x, cx);
        }
        if let Drag::Edge { clip, edge, to, cut, .. } = drag
            && cut > Time::ZERO
        {
            self.edit_open("trim", cx, |p| p.trim(clip, edge, to));
        }
        self.finish_edit(cx);
    }

    fn timeline_wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (dx, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
        let (x, _) = self.on_tracks(e.position);
        // Over the tracks' heads and the scroll bar the wheel goes through the tracks.
        let place = self.timeline.scroll.place.get();
        let on_bar = self.timeline.scroll.content_height.get() > f32::from(place.size.height) && e.position.x >= place.right() - px(scroll_bar::SIZE);
        if sharex_ui::keys::ctrl_held(&e.modifiers) {
            self.timeline.view.zoom_at(1.25f64.powf(dy), x.max(0.0));
        } else if e.modifiers.shift || x < 0.0 || on_bar {
            self.timeline.view.scroll_y -= dy as f32 * 60.0;
        } else {
            self.timeline.view.scroll -= (dx + dy) * 90.0;
        }
        cx.notify();
    }

    fn clip_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What the menu does, it does at the playhead.
        self.end_hover(cx);
        let (x, y) = self.on_tracks(e.position);
        let Hit::Clip { clip, .. } = layout::hit(self.project(), &self.timeline.view, x, y) else { return };
        if !self.selection.contains(&clip) {
            self.selection = vec![clip];
        }
        let editable = self.selection.iter().any(|&c| self.project().is_editable(c));
        // The menu is the selected clips': they are cut where the playhead is inside them.
        let trims = self.can_trim();
        let entries = vec![
            self.entry(tr(v::Split), i::SCISSORS, "S", window, cx, |this, _, cx| this.split(cx)).enabled(trims),
            self.entry(tr(v::TrimStart), vi::TRIM_START, "Q", window, cx, |this, _, cx| this.trim_to_playhead(Edge::Start, cx)).enabled(trims),
            self.entry(tr(v::TrimEnd), vi::TRIM_END, "W", window, cx, |this, _, cx| this.trim_to_playhead(Edge::End, cx)).enabled(trims),
            self.entry(tr(im::EditorView_Duplicate), i::DUPLICATE, "Ctrl+D", window, cx, |this, _, cx| this.duplicate(cx)).enabled(editable),
            self.entry(tr(v::DetachSound), i::AUDIO, "", window, cx, |this, _, cx| this.detach_sound(cx)).enabled(self.can_detach()),
            sharex_ui::flyout::FlyoutEntry::Separator,
            self.entry(tr(ph::EditorCommands_Delete), i::TRASH, "Delete", window, cx, |this, _, cx| this.delete(false, cx)).enabled(editable),
            self.entry(tr(v::DeleteAndCloseGap), vi::CLOSE_GAP, "Shift+Delete", window, cx, |this, _, cx| this.delete(true, cx)).enabled(editable),
        ];
        self.open_menu(e.position, entries, cx);
    }

    /// A media file from the shelf let go over the tracks.
    fn drop_media(&mut self, d: &DraggedMedia, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.on_tracks(at);
        let view = self.timeline.view;
        let (media, time) = (d.media, view.time(x).max(Time::ZERO));
        let placed = self.edit(cx, |p| {
            let item = p.media_item(media).cloned()?;
            p.adopt_canvas(&item);
            let kind = if item.is_visual() { TrackKind::Visual } else { TrackKind::Sound };
            let track = match layout::hit(p, &view, x, y) {
                Hit::Track(t) => Some(p.tracks[t].id),
                Hit::Clip { clip, .. } => p.find(clip).map(|(t, _)| p.tracks[t].id),
                Hit::Above | Hit::Below => None,
            };
            // On a track of the other kind, or none, it gets a new one; the first picture goes on the main track.
            let good = |t: &Id| p.track(*t).is_some_and(|t| t.kind == kind && !t.locked);
            let empty = |t: &Id| p.track(*t).is_some_and(|t| t.clips.is_empty());
            let track = track.filter(good).or_else(|| p.main_track().filter(|t| empty(t) && good(t)));
            let track = track.unwrap_or_else(|| p.add_track(kind));
            crate::window::place_media(p, media, Some((track, time)))
        });
        self.selection = placed.into_iter().collect();
        cx.notify();
    }

    pub(crate) fn render_timeline(&mut self, tall: f32, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let known = self.timeline.bounds.get().size;
        let (width, height) = (f32::from(known.width), f32::from(known.height));
        let duration = self.project().duration();
        if self.timeline.fit_next && width > 0.0 && duration > Time::ZERO {
            self.timeline.fit_next = false;
            self.timeline.view.fit(duration, width);
        }
        if self.player.is_playing() && self.timeline.drag.is_none() {
            self.timeline.view.follow(self.player.position(), width);
        }
        let content = layout::content_height(self.project());
        let scroll = self.timeline.scroll.clone();
        if let Some(top) = scroll.asked.take() {
            self.timeline.view.scroll_y = top;
        }
        self.timeline.view.clamp(duration, (width, height), content);
        scroll.top.set(self.timeline.view.scroll_y);
        scroll.content_height.set(content);
        let view = self.timeline.view;
        let project = self.project().clone();
        let mut heads = Vec::new();
        for (track, row) in project.tracks.iter().zip(layout::rows(&project)) {
            // Counted from the main track up, and the sound tracks down.
            let same = |t: &&Track| t.kind == track.kind;
            let place = project.tracks.iter().filter(same).position(|t| t.id == track.id).unwrap_or(0);
            let number = if track.kind == TrackKind::Visual { project.tracks.iter().filter(same).count() - place } else { place + 1 };
            heads.push(self.track_head(track, number, row, view.scroll_y, cx));
        }
        div()
            .flex_none()
            .h(px(tall))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(c::DEEP))
            .child(self.clip_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.timeline_wheel(e, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(HEADER_WIDTH))
                            .flex()
                            .flex_col()
                            .bg(hsla(c::DEEP))
                            .scaled_border_r(1.0)
                            .border_color(hsla(c::GUTTER))
                            .child(div().flex_none().h(px(RULER_HEIGHT)).bg(hsla(RULER)))
                            .child(div().relative().flex_1().min_h_0().w_full().overflow_hidden().children(heads)),
                    )
                    .child(
                        div()
                            .id("ve-tracks")
                            .flex_1()
                            .min_w_0()
                            .relative()
                            .overflow_hidden()
                            .child(self.tracks_surface(p, cx))
                            .on_drop(cx.listener(|this, d: &DraggedMedia, window, cx| this.drop_media(d, window.mouse_position(), cx)))
                            .vertical_scroll_bar(&scroll, cx),
                    ),
            )
            .child(self.overview(p, cx))
    }

    /// What to do with the clips, and how much of the timeline shows.
    fn clip_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selection.iter().any(|&id| self.project().is_editable(id));
        let any = !self.project().is_empty();
        let trims = self.can_trim();
        let bar = |d: gpui::Div| d.flex().items_center().gap(px(2.0));
        let zoom = self.timeline.view.zoom;
        div()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .bg(hsla(c::CHROME))
            .scaled_border_b(1.0)
            .border_color(hsla(c::GUTTER))
            .child(
                bar(div())
                    .child(tool_button("ve-undo", i::UNDO, tr(ph::EditorCommands_Undo), self.history.can_undo(), false, cx.listener(|this, _, _, cx| this.undo(cx))))
                    .child(tool_button("ve-redo", i::REDO, tr(ph::EditorCommands_Redo), self.history.can_redo(), false, cx.listener(|this, _, _, cx| this.redo(cx))))
                    .child(vsep())
                    .child(tool_button("ve-split", i::SCISSORS, tr(v::Split), self.can_split(), false, cx.listener(|this, _, _, cx| this.split(cx))))
                    .child(tool_button("ve-trim-start", vi::TRIM_START, tr(v::TrimStart), trims, false, cx.listener(|this, _, _, cx| this.trim_to_playhead(Edge::Start, cx))))
                    .child(tool_button("ve-trim-end", vi::TRIM_END, tr(v::TrimEnd), trims, false, cx.listener(|this, _, _, cx| this.trim_to_playhead(Edge::End, cx))))
                    .child(vsep())
                    .child(tool_button("ve-duplicate", i::DUPLICATE, tr(im::EditorView_Duplicate), selected, false, cx.listener(|this, _, _, cx| this.duplicate(cx))))
                    .child(tool_button("ve-detach", i::AUDIO, tr(v::DetachSound), self.can_detach(), false, cx.listener(|this, _, _, cx| this.detach_sound(cx))))
                    .child(tool_button("ve-delete", i::TRASH, tr(ph::EditorCommands_Delete), selected, false, cx.listener(|this, _, _, cx| this.delete(false, cx))))
                    .child(tool_button("ve-close-gap", vi::CLOSE_GAP, tr(v::DeleteAndCloseGap), selected, false, cx.listener(|this, _, _, cx| this.delete(true, cx))))
                    .child(vsep())
                    .child(tool_button("ve-add-visual", vi::ADD_VISUAL_TRACK, tr(v::AddVisualTrack), true, false, cx.listener(|this, _, _, cx| {
                        this.edit(cx, |p| p.add_track(TrackKind::Visual));
                    })))
                    .child(tool_button("ve-add-sound", vi::ADD_SOUND_TRACK, tr(v::AddSoundTrack), true, false, cx.listener(|this, _, _, cx| {
                        this.edit(cx, |p| p.add_track(TrackKind::Sound));
                    }))),
            )
            .child(
                bar(div())
                    .child(tool_button("ve-snap", vi::MAGNET, tr(ph::EditorCommands_Snap), true, self.timeline.snapping, cx.listener(|this, _, _, cx| this.toggle_snapping(cx))))
                    .child(vsep())
                    .child(tool_button("ve-zoom-fit", i::MOVE_HORIZONTAL, tr(im::ZoomPickerDropdown_ZoomtoFit), any, false, cx.listener(|this, _, _, cx| this.fit_timeline(cx))))
                    .child(tool_button("ve-zoom-out", i::MINUS, tr(ph::EditorCommands_ZoomOut), any, false, cx.listener(|this, _, _, cx| this.zoom_timeline(0.8, cx))).icon_size(13.0))
                    .child(
                        // By doublings, as the eye takes it.
                        Slider::new("ve-timeline-zoom", zoom.log2() as f32, layout::ZOOMS.0.log2() as f32, layout::ZOOMS.1.log2() as f32)
                            .compact()
                            .step(0.0)
                            .small_change(0.25)
                            .large_change(1.0)
                            .width(110.0)
                            .name(tr(v::Zoom))
                            .on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, value: f32, _, cx| {
                                let factor = f64::from(value).exp2() / this.timeline.view.zoom;
                                this.zoom_timeline(factor, cx);
                            })),
                    )
                    .child(tool_button("ve-zoom-in", i::PLUS, tr(ph::EditorCommands_ZoomIn), any, false, cx.listener(|this, _, _, cx| this.zoom_timeline(1.25, cx))).icon_size(13.0)),
            )
    }

    fn track_head(&self, track: &Track, number: usize, (top, height): (f32, f32), scroll: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = track.id;
        let main = self.project().main_track() == Some(id);
        let visual = track.kind == TrackKind::Visual;
        let button = |name: &str, icon, tip, active, act: ClickAction| {
            div().id(SharedString::from(format!("{name}-{}", id.0))).child(tool_button("b", icon, tip, true, active, act).size(22.0, 22.0).icon_size(13.0))
        };
        let (packed, locked) = (track.packed, track.locked);
        div()
            .id(("ve-track", id.0 as usize))
            .absolute()
            .top(px(top - scroll))
            .left_0()
            .right_0()
            .h(px(height))
            .pl(px(8.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .gap(px(1.0))
            .bg(hsla(c::CHROME))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(hsla(if main { c::WHITE } else { c::TEXT_DIM }))
                    .when(main, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(sharex_ui::icon(if visual { i::FILM } else { i::AUDIO }, 13.0, if main { c::WHITE } else { c::TEXT_DIM }))
                    .child(number.to_string()),
            )
            .when(visual, |d| {
                d.child(button("hide", if track.hidden { vi::EYE_OFF } else { i::EYE }, tr(if track.hidden { ph::EditorCommands_Show } else { h::ImagePreviewVisibility_Hide }), track.hidden, Box::new(self.track_toggle(id, |t| t.hidden = !t.hidden, cx))))
            })
            .child(button("mute", if track.muted { i::MUTE } else { i::VOLUME }, tr(if track.muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), track.muted, Box::new(self.track_toggle(id, |t| t.muted = !t.muted, cx))))
            .child(button("lock", if track.locked { i::LOCK } else { vi::LOCK_OPEN }, tr(if track.locked { v::UnlockTrack } else { v::LockTrack }), track.locked, Box::new(self.track_toggle(id, |t| t.locked = !t.locked, cx))))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                let entries = vec![
                    this.entry(tr(v::KeepClipsTogether), vi::CLOSE_GAP, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.set_packed(id, !packed))).toggle(sharex_ui::flyout::Toggle::CheckBox(packed)).enabled(!locked),
                    this.entry(tr(mn::AccessibleName_Remove), i::TRASH, "", window, cx, move |this, _, cx| {
                        this.edit(cx, |p| p.remove_track(id));
                    })
                    .enabled(!main && !locked),
                ];
                this.open_menu(e.position, entries, cx);
            }))
    }

    fn track_toggle(&self, id: Id, set: fn(&mut Track), cx: &mut Context<Self>) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
        let view = cx.entity().downgrade();
        move |_, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.edit(cx, |p| {
                    if let Some(t) = p.tracks.iter_mut().find(|t| t.id == id) {
                        set(t);
                    }
                });
            });
        }
    }

    /// The ruler and the tracks.
    fn tracks_surface(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity().downgrade();
        let bounds_cell = self.timeline.bounds.clone();
        let scroll_place = self.timeline.scroll.place.clone();
        let bar_room = px(scroll_bar::reserved_width(&self.timeline.scroll, cx));
        let resized = entity.clone();
        let p = p.clone();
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
                    let mouse = window.mouse_position();
                    let at = this.on_tracks(mouse);
                    let over_edge = || hitbox.is_hovered(window) && at.1 >= 0.0 && matches!(layout::hit(this.project(), &this.timeline.view, at.0, at.1), Hit::Clip { edge: Some(_), .. });
                    if match this.timeline.drag {
                        Some(drag) => matches!(drag, Drag::Edge { .. }),
                        None => over_edge(),
                    } {
                        window.set_cursor_style(CursorStyle::ResizeLeftRight, &hitbox);
                    }
                });
                let (down, drag, up) = (entity.clone(), entity.clone(), entity.clone());
                let (over, exit) = (hitbox.clone(), entity.clone());
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = exit.update(cx, |this, cx| this.pointer_left(cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    let _ = down.update(cx, |this, cx| match e.button {
                        MouseButton::Left => this.timeline_down(e, window, cx),
                        MouseButton::Right => this.clip_menu(e, window, cx),
                        _ => {}
                    });
                    cx.stop_propagation();
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let free = over.is_hovered(window) && e.pressed_button.is_none() && !cx.has_active_drag();
                    let _ = drag.update(cx, |this, cx| {
                        let rests = this.timeline.pointer.replace(e.position) == Some(e.position);
                        if this.timeline.drag.is_some() {
                            if e.pressed_button == Some(MouseButton::Left) { this.timeline_move(e.position, cx) } else { this.timeline_up(cx) }
                        } else if free {
                            // The pointer's look follows the edges too.
                            if !rests {
                                this.timeline_hover(e.position, cx);
                            }
                        } else {
                            this.end_hover(cx);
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

    /// The whole project in a strip, with the part the tracks show framed: drag the frame to go elsewhere.
    fn overview(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity().downgrade();
        let place = self.timeline.overview.clone();
        let p = p.clone();
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                place.set(bounds);
                let Some(this) = entity.upgrade() else { return };
                let this = this.read(cx);
                let project = this.project();
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let seconds = overview_seconds(project);
                let x = |s: f64| (s / seconds) as f32 * width;
                let line = (height - 6.0) / project.tracks.len().max(1) as f32;
                for (i, track) in project.tracks.iter().enumerate() {
                    for clip in &track.clips {
                        let kind = clip_kind(project, track, clip);
                        let (from, to) = (x(clip.start.seconds()), x(clip.end().seconds()));
                        let b = Bounds::new(point(bounds.origin.x + px(from), bounds.origin.y + px(3.0 + i as f32 * line)), size(px((to - from - 0.5).max(1.0)), px((line - 1.0).max(1.0))));
                        window.paint_quad(gpui::fill(b, hsla(clip_color(kind))));
                    }
                }
                let now = x(this.player.position().seconds());
                window.paint_quad(gpui::fill(Bounds::new(point(bounds.origin.x + px(now - 0.5), bounds.origin.y), size(px(1.0), bounds.size.height)), hsla(p.accent_icon)));
                let view = this.timeline.view;
                let shown = f64::from(f32::from(this.timeline.bounds.get().size.width)) / view.zoom;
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
        div().flex_none().h(px(OVERVIEW_HEIGHT)).bg(hsla(RULER)).scaled_border_t(1.0).border_color(hsla(c::GUTTER)).pl(px(HEADER_WIDTH)).child(surface)
    }
}

/// The seconds the overview spans: the project with a little room.
fn overview_seconds(project: &Project) -> f64 {
    (project.duration().seconds() * 1.05).max(1.0)
}

/// Text on the timeline, on one line.
fn text(text: impl Into<SharedString>, at: Point<Pixels>, height: f32, size_: f32, color: Hsla, window: &mut Window, cx: &mut App) {
    let text = text.into();
    let run = TextRun { len: text.len(), font: sharex_ui::fonts::font(Theme::get(cx).font_family), color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size_), &[run], None);
    let _ = line.paint(at, px(height), gpui::TextAlign::Left, None, window, cx);
}

/// How long a cut is: `0.27s`, `1.6s`, and from a minute on `01:05.20`.
fn cut_label(length: Time) -> String {
    let seconds = length.seconds();
    if seconds >= 60.0 {
        return format_time(length);
    }
    // Single frames count in a short one.
    let number = if seconds < 1.0 { format!("{seconds:.2}") } else { format!("{seconds:.1}") };
    tr(v::SecondsShort).replace("{0}", &number)
}

/// A clip's place in two: what stays of it, and the `cut` pixels that go at `edge`.
fn split_place(place: Bounds<Pixels>, edge: Edge, cut: Pixels) -> (Bounds<Pixels>, Bounds<Pixels>) {
    // A frame is left of a clip, however narrow.
    let cut = cut.min(place.size.width - px(2.0)).max(px(0.0));
    let part = |x: Pixels, width: Pixels| Bounds::new(point(x, place.origin.y), size(width, place.size.height));
    let rest = place.size.width - cut;
    match edge {
        Edge::Start => (part(place.left() + cut, rest), part(place.left(), cut)),
        Edge::End => (part(place.left(), rest), part(place.left() + rest, cut)),
    }
}

/// How long the part being cut off is, in the middle of what can be seen of it. It goes over the clips beside a part too
/// narrow for it.
fn paint_cut_label(length: Time, gone: Bounds<Pixels>, tracks: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    const HEIGHT: f32 = 17.0;
    let shown = gone.intersect(&tracks);
    if shown.size.width <= px(0.0) || shown.size.height <= px(0.0) {
        return;
    }
    let label = SharedString::from(cut_label(length));
    let mut font = sharex_ui::fonts::font(Theme::get(cx).font_family);
    font.weight = gpui::FontWeight::SEMIBOLD;
    let run = TextRun { len: label.len(), font, color: hsla(c::WHITE), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(label, px(11.0), &[run], None);
    let width = line.width + px(12.0);
    let x = (shown.center().x - width / 2.0).min(tracks.right() - width - px(2.0)).max(tracks.left() + px(2.0));
    let pill = Bounds::new(point(x, gone.center().y - px(HEIGHT / 2.0)), size(width, px(HEIGHT)));
    window.paint_quad(gpui::fill(pill, hsla(CUT_LABEL)).corner_radii(Corners::all(px(5.0))));
    let _ = line.paint(point(x + px(6.0), pill.origin.y), px(HEIGHT), gpui::TextAlign::Left, None, window, cx);
}

/// A time on the ruler: `1:05`, and with frames when they are what is counted.
fn ruler_label(time: Time, frames: Option<i64>) -> String {
    let full = format_time(time);
    let (whole, _) = full.split_once('.').unwrap_or((&full, ""));
    match frames {
        Some(n) => format!("{whole}:{n:02}"),
        None => whole.to_owned(),
    }
}

impl VideoEditorWindow {
    /// The ruler over the tracks, the tracks in `tracks`, and the playhead over both.
    fn paint_surface(&self, bounds: Bounds<Pixels>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let view = self.timeline.view;
        self.paint_ruler(bounds, window, cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds: tracks }), |window| {
            let mut label = None;
            for (track, (top, height)) in self.project().tracks.iter().zip(layout::rows(self.project())) {
                let row = Bounds::new(point(tracks.origin.x, tracks.origin.y + px(top - view.scroll_y)), size(tracks.size.width, px(height)));
                window.paint_quad(gpui::fill(row, hsla(LANE)));
                for (index, clip) in track.clips.iter().enumerate() {
                    let (from, to) = (view.x(clip.start), view.x(clip.end()));
                    if to < 0.0 || from > f32::from(tracks.size.width) {
                        continue;
                    }
                    // A hairline between two clips that touch.
                    let place = Bounds::new(point(tracks.origin.x + px(from), row.origin.y), size(px((to - from - 1.0).max(2.0)), px(height)));
                    let cut = self.cut_of(clip.id).map(|(edge, length)| (length, split_place(place, edge, px((length.seconds() * view.zoom) as f32))));
                    let (kept, gone) = cut.map_or((place, None), |(_, (kept, gone))| (kept, Some(gone)));
                    self.paint_clip(track, index, place, kept, gone, tracks, p, window, cx);
                    label = label.or(cut.map(|(length, (_, gone))| (length, gone)));
                }
            }
            if let Some((length, gone)) = label {
                paint_cut_label(length, gone, tracks, window, cx);
            }
        });
        // What a drag caught on, then the playhead over everything.
        let line = |time: Time, width: f32, color: Rgba8, window: &mut Window| {
            let x = tracks.origin.x + px(view.x(time) - width / 2.0);
            window.paint_quad(gpui::fill(Bounds::new(point(x, bounds.origin.y), size(px(width), bounds.size.height)), hsla(color)));
        };
        if let Some(time) = self.timeline.caught {
            line(time, 1.0, p.status_success, window);
        }
        if let Some(time) = self.hover_time() {
            line(time, 1.0, p.accent_icon.with_alpha(0x90), window);
        }
        let now = self.player.position();
        line(now, 1.5, p.accent_icon, window);
        let x = tracks.origin.x + px(view.x(now));
        // Its head: a marker that points at the line.
        let top = bounds.origin.y + px(RULER_HEIGHT - 15.0);
        let mut head = gpui::PathBuilder::fill();
        head.add_polygon(&[(-5.5, 0.0), (5.5, 0.0), (5.5, 8.0), (0.0, 14.0), (-5.5, 8.0)].map(|(dx, dy)| point(x + px(dx), top + px(dy))), true);
        if let Ok(head) = head.build() {
            window.paint_path(head, hsla(p.accent_icon));
        }
    }

    fn paint_ruler(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let view = self.timeline.view;
        let rate = self.project().canvas.rate;
        let (step, parts) = layout::ruler_step(view.zoom, rate.frame());
        let ruler = Bounds::new(bounds.origin, size(bounds.size.width, px(RULER_HEIGHT)));
        window.paint_quad(gpui::fill(ruler, hsla(RULER)));
        let first = view.time(0.0).0.div_euclid(step.0);
        let last = view.time(f32::from(bounds.size.width)).0.div_euclid(step.0);
        let by_frame = step.0 < sharex_video_editor::time::TICKS;
        for n in first..=last {
            let time = Time(n * step.0);
            for part in 0..parts {
                let x = view.x(time + Time(step.0 * part / parts));
                let height = if part == 0 { 9.0 } else { 4.0 };
                let tick = Bounds::new(point(bounds.origin.x + px(x), ruler.bottom() - px(height)), size(px(1.0), px(height)));
                window.paint_quad(gpui::fill(tick, hsla(if part == 0 { c::TEXT_DISABLED } else { c::FIELD_BORDER })));
            }
            let frames = by_frame.then(|| rate.frame_at(time) - rate.frame_at(Time(time.0.div_euclid(sharex_video_editor::time::TICKS) * sharex_video_editor::time::TICKS)));
            text(ruler_label(time, frames), point(bounds.origin.x + px(view.x(time) + 4.0), bounds.origin.y + px(2.0)), 14.0, 10.0, hsla(c::TEXT_DIM), window, cx);
        }
    }

    /// Clip `index` of `track` at `place`. While a drag cuts some of it off, that is `gone` and the rest `kept`, which is all of it otherwise.
    #[allow(clippy::too_many_arguments)]
    fn paint_clip(&self, track: &Track, index: usize, place: Bounds<Pixels>, kept: Bounds<Pixels>, gone: Option<Bounds<Pixels>>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let clip = &track.clips[index];
        let media = self.project().media_of(clip);
        let kind = clip_kind(self.project(), track, clip);
        let selected = self.selection.contains(&clip.id);
        let dim = track.hidden || track.locked || (track.kind == TrackKind::Sound && (track.muted || clip.sound.muted));
        let base = clip_color(kind);
        let radius = px(3.0).min(place.size.width / 2.0);
        window.paint_quad(gpui::fill(place, hsla(base)).corner_radii(Corners::all(radius)));
        // What lies outside the window costs nothing.
        let shown = place.intersect(&tracks);
        window.with_content_mask(Some(gpui::ContentMask { bounds: shown }), |window| {
            let inner = Bounds::new(point(place.origin.x, place.origin.y + px(NAME_HEIGHT)), size(place.size.width, place.size.height - px(NAME_HEIGHT + 2.0)));
            if let Some(media) = media {
                if track.kind == TrackKind::Visual
                    && let Some(strip) = self.strips.get(&media.path)
                {
                    self.paint_pictures(clip, strip, inner, shown, window);
                }
                if let Some(levels) = self.levels.get(&media.path).filter(|_| media.has_audio && !clip.sound.muted) {
                    // Over the pictures only the lower part.
                    let part = if track.kind == TrackKind::Visual { 0.45 } else { 1.0 };
                    let height = inner.size.height * part;
                    let area = Bounds::new(point(inner.origin.x, inner.bottom() - height), size(inner.size.width, height));
                    self.paint_levels(clip, levels, area, shown, p.text.with_alpha(if track.kind == TrackKind::Visual { 0xB0 } else { 0xD0 }), window);
                }
            }
            // How a clip comes and goes: a wedge as long as it takes.
            let zoom = self.timeline.view.zoom;
            let wedge = |length: Time| px((length.seconds() * zoom) as f32);
            let (entry, exit) = scene::transition_lengths(track, index);
            for (length, coming) in [(entry, true), (exit, false)] {
                if length <= Time::ZERO {
                    continue;
                }
                let (top, bottom) = (place.top(), place.bottom());
                let (edge, inner) = if coming { (place.left(), place.left() + wedge(length)) } else { (place.right(), place.right() - wedge(length)) };
                let mut path = gpui::PathBuilder::fill();
                path.move_to(point(edge, top));
                path.line_to(point(inner, top));
                path.line_to(point(edge, bottom));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, hsla(c::DEEP.with_alpha(0x90)));
                }
            }
            if let Some(gone) = gone {
                window.paint_quad(gpui::fill(gone, hsla(CUT)));
            }
            if kept.size.width > px(26.0) {
                let color = Rgba8::argb(0xE8FFFFFF);
                let speed = clip.source().map(|s| s.speed).filter(|s| *s != 1.0).map(|s| format!("{s}×  ")).unwrap_or_default();
                // The name stays in sight while its clip runs out on the left.
                let x = kept.origin.x.max(tracks.origin.x) + px(7.0);
                text(format!("{speed}{}", self.clip_name(clip)), point(x, place.origin.y), NAME_HEIGHT, 11.0, hsla(color), window, cx);
            }
        });
        if dim {
            window.paint_quad(gpui::fill(place, hsla(c::DEEP.with_alpha(0x90))).corner_radii(Corners::all(radius)));
        }
        if selected {
            window.paint_quad(gpui::quad(kept, Corners::all(radius), gpui::transparent_black(), Edges::all(px(1.5)), hsla(p.accent_icon), gpui::BorderStyle::Solid));
            // Grips where the clip can be trimmed.
            if !track.locked && kept.size.width > px(24.0) {
                for x in [kept.left() + px(3.5), kept.right() - px(5.5)] {
                    let grip = Bounds::new(point(x, kept.center().y - px(8.0)), size(px(2.0), px(16.0)));
                    window.paint_quad(gpui::fill(grip, hsla(p.accent_icon)).corner_radii(Corners::all(px(1.0))));
                }
            }
        }
    }

    /// The clip's pictures side by side, each the one of the time under its middle.
    fn paint_pictures(&self, clip: &Clip, strip: &crate::window::Strip, area: Bounds<Pixels>, shown: Bounds<Pixels>, window: &mut Window) {
        let Some((_, aspect)) = strip.at(Time::ZERO) else { return };
        let width = (f32::from(area.size.height) * aspect).max(8.0);
        let first = (f32::from(shown.left() - area.left()) / width).floor().max(0.0) as i64;
        let last = (f32::from(shown.right() - area.left()) / width).ceil() as i64;
        for n in first..last {
            let left = area.left() + px(n as f32 * width);
            let time = clip.start + Time::from_seconds(f64::from((n as f32 + 0.5) * width) / self.timeline.view.zoom);
            let Some((image, _)) = strip.at(clip.source_time(time.min(clip.end()))) else { continue };
            let tile = Bounds::new(point(left, area.top()), size(px(width), area.size.height));
            let _ = window.paint_image(tile, tile, Corners::default(), image.clone(), 0, false);
        }
    }

    /// The clip's sound as bars, 2 pixels wide.
    fn paint_levels(&self, clip: &Clip, levels: &[u8], area: Bounds<Pixels>, shown: Bounds<Pixels>, color: Rgba8, window: &mut Window) {
        const BAR: f32 = 2.0;
        let zoom = self.timeline.view.zoom;
        let first = (f32::from(shown.left() - area.left()) / BAR).floor().max(0.0) as i64;
        let last = (f32::from(shown.right() - area.left()).max(0.0) / BAR).ceil() as i64;
        let height = f32::from(area.size.height);
        let level_at = |bar: i64| {
            let time = clip.start + Time::from_seconds(bar as f64 * f64::from(BAR) / zoom);
            (clip.source_time(time).seconds() * LEVELS as f64).max(0.0) as usize
        };
        let color = hsla(color);
        for bar in first..last {
            let from = level_at(bar);
            let to = level_at(bar + 1).max(from + 1).min(levels.len());
            let Some(peak) = levels.get(from..to).and_then(|l| l.iter().max()) else { continue };
            // Loudness as it is heard: quiet sound still shows.
            let tall = ((f32::from(*peak) / 255.0).powf(0.6) * clip.sound.volume.min(1.5) as f32 * height).clamp(1.0, height);
            let b = Bounds::new(point(area.left() + px(bar as f32 * BAR), area.bottom() - px(tall)), size(px(BAR - 0.5), px(tall)));
            window.paint_quad(gpui::fill(b, color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_says_how_long_it_is() {
        for (seconds, label) in [(1.0 / 30.0, "0.03s"), (0.5, "0.50s"), (1.6, "1.6s"), (59.0, "59.0s"), (65.2, "01:05.20")] {
            assert_eq!(cut_label(Time::from_seconds(seconds)), label);
        }
    }

    #[test]
    fn a_cut_divides_the_place_of_its_clip() {
        let part = |x: f32, width: f32| Bounds::new(point(px(x), px(5.0)), size(px(width), px(58.0)));
        assert_eq!(split_place(part(100.0, 200.0), Edge::Start, px(50.0)), (part(150.0, 150.0), part(100.0, 50.0)));
        assert_eq!(split_place(part(100.0, 200.0), Edge::End, px(50.0)), (part(100.0, 150.0), part(250.0, 50.0)));
        // Something is always left to see.
        assert_eq!(split_place(part(100.0, 200.0), Edge::Start, px(200.0)), (part(298.0, 2.0), part(100.0, 198.0)));
    }

    #[test]
    fn ruler_labels_count_seconds_or_frames() {
        assert_eq!(ruler_label(Time::from_seconds(65.0), None), "01:05");
        assert_eq!(ruler_label(Time::from_seconds(1.5), Some(15)), "00:01:15");
    }
}
