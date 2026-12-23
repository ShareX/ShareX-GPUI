//! The timeline of both windows: a ruler, the place for the tracks, and under them a strip that shows the whole project at
//! once. What is on the tracks, and what a press there does, is the window's ([`VideoWindow`]).

use crate::controls::{tool_button, vsep};
use crate::host::VideoWindow;
use crate::layout::{self, View, OVERVIEW_HEIGHT, RULER_HEIGHT};
use crate::media::{MediaPreviews, Strip};
use gpui::component::scroll::ScrollbarHandle;
use gpui::{
    canvas, div, point, px, size, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Edges, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Styled, TextRun, Window,
};
use sharex_icons::{app as i, video_editor as vi};
use sharex_l10n::{image_editor as im, photo_editor as ph, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::scroll_bar;
use sharex_ui::slider::Slider;
use sharex_ui::{hsla, Theme};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::{Clip, Content, Media, MediaKind, Project, Track, TrackKind};
use sharex_video_editor::previews::LEVELS;
use sharex_video_editor::time::{format_time, FrameRate, Time};
use std::cell::Cell;
use std::rc::Rc;

/// The bar over the tracks with what to do with the clips.
pub const BAR_HEIGHT: f32 = 32.0;
/// A track under its clips, and the ruler.
pub const LANE: Rgba8 = Rgba8::rgb(0x2D2D2D);
pub const RULER: Rgba8 = Rgba8::rgb(0x2C2C2C);
/// The bar at the top of a clip with its name.
pub const NAME_HEIGHT: f32 = 17.0;
/// Over what a drag cuts off a clip, and the label with how long that is.
pub const CUT: Rgba8 = Rgba8::argb(0xD0481C20);
const CUT_LABEL: Rgba8 = Rgba8::rgb(0xD92D2D);
/// Over what a trim leaves out.
pub const LEFT_OUT: Rgba8 = Rgba8::argb(0xB0141414);

/// What is dragged on the timeline.
#[derive(Clone, Copy, Debug)]
pub enum Drag<G> {
    Playhead,
    /// The window on the overview, held this far from its left end.
    Overview { hold: f32 },
    /// Something on the tracks.
    Own(G),
}

/// The pointer over the tracks or the ruler, with nothing pressed.
#[derive(Clone, Copy, Debug)]
pub struct Hover {
    /// Its distance from the tracks' left end.
    pub x: f32,
    /// Whether the stage shows the picture there: not when it moved while the project played.
    pub picture: bool,
}

/// The tracks as their scroll bar sees them.
#[derive(Clone, Default)]
pub(crate) struct TracksScroll {
    /// The tracks, with the room kept beside them for a bar that always stays expanded.
    pub place: Rc<Cell<Bounds<Pixels>>>,
    pub content_height: Rc<Cell<f32>>,
    /// The view's `scroll_y` as last drawn.
    pub top: Rc<Cell<f32>>,
    /// Where the bar was moved since. The wheel changes the view itself, so the bar doesn't take its steps for its own.
    pub asked: Rc<Cell<Option<f32>>>,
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

pub struct Timeline<G> {
    pub view: View,
    pub snapping: bool,
    /// Where the tracks were last drawn.
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub scroll: TracksScroll,
    /// Shows all of the project as soon as the width is known.
    pub fit_next: bool,
    pub drag: Option<Drag<G>>,
    pub hover: Option<Hover>,
    /// Whether the pointer was in the window when it was last drawn.
    pub inside: bool,
    /// Where the pointer was last seen: the system also reports a pointer that hasn't moved.
    pub pointer: Option<Point<Pixels>>,
    /// The time a dragged edge caught on.
    pub caught: Option<Time>,
    /// The overview's place.
    pub overview: Rc<Cell<Bounds<Pixels>>>,
}

impl<G> Default for Timeline<G> {
    fn default() -> Self {
        Self { view: View::default(), snapping: true, bounds: Default::default(), scroll: Default::default(), fit_next: true, drag: None, hover: None, inside: false, pointer: None, caught: None, overview: Default::default() }
    }
}

/// What a clip is, for its colour.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Media(MediaKind),
    /// Text and shapes.
    Drawn,
    /// Regions and zooms.
    Effect,
}

pub fn clip_kind(project: &Project, track: &Track, clip: &Clip) -> ClipKind {
    match &clip.content {
        // Sound taken from a video looks like sound.
        _ if track.kind == TrackKind::Sound => ClipKind::Media(MediaKind::Audio),
        Content::Media(_) => ClipKind::Media(project.media_of(clip).map_or(MediaKind::Video, |m| m.kind)),
        Content::Text(_) | Content::Shape(_) => ClipKind::Drawn,
        Content::Region(_) | Content::Zoom(_) => ClipKind::Effect,
    }
}

pub fn clip_color(kind: ClipKind) -> Rgba8 {
    Rgba8::rgb(match kind {
        ClipKind::Media(MediaKind::Video) => 0x2C5876,
        ClipKind::Media(MediaKind::Image) => 0x57477F,
        ClipKind::Media(MediaKind::Audio) => 0x2A6650,
        ClipKind::Drawn => 0x7B5C28,
        ClipKind::Effect => 0x7D3E57,
    })
}

/// The buttons on the right of the bar over the tracks: snapping, and how much of the timeline shows.
pub fn view_controls<V: VideoWindow>(this: &V, cx: &mut Context<V>) -> gpui::Div {
    let any = !this.project().is_empty();
    let zoom = this.timeline().view.zoom;
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
            .child(tool_button("ve-snap", vi::MAGNET, tr(ph::EditorCommands_Snap), true, this.timeline().snapping, cx.listener(|this: &mut V, _, _, cx| this.toggle_snapping(cx))))
            .child(vsep())
            .child(tool_button("ve-zoom-fit", i::MOVE_HORIZONTAL, tr(im::ZoomPickerDropdown_ZoomtoFit), any, false, cx.listener(|this: &mut V, _, _, cx| this.fit_timeline(cx))))
            .child(tool_button("ve-zoom-out", i::MINUS, tr(ph::EditorCommands_ZoomOut), any, false, cx.listener(|this: &mut V, _, _, cx| this.zoom_timeline(0.8, cx))).icon_size(13.0))
            .child(
                // By doublings, as the eye takes it.
                Slider::new("ve-timeline-zoom", zoom.log2() as f32, layout::ZOOMS.0.log2() as f32, layout::ZOOMS.1.log2() as f32)
                    .compact()
                    .step(0.0)
                    .small_change(0.25)
                    .large_change(1.0)
                    .width(110.0)
                    .name(tr(v::Zoom))
                    .on_change(sharex_ui::fields::by_value(cx, |this: &mut V, value: f32, _, cx| {
                        let factor = f64::from(value).exp2() / this.timeline().view.zoom;
                        this.zoom_timeline(factor, cx);
                    })),
            )
            .child(tool_button("ve-zoom-in", i::PLUS, tr(ph::EditorCommands_ZoomIn), any, false, cx.listener(|this: &mut V, _, _, cx| this.zoom_timeline(1.25, cx))).icon_size(13.0))
}

/// The ruler and the tracks.
pub fn surface<V: VideoWindow>(this: &V, p: &Palette, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let entity = cx.entity().downgrade();
    let bounds_cell = this.timeline().bounds.clone();
    let scroll_place = this.timeline().scroll.place.clone();
    let bar_room = px(scroll_bar::reserved_width(&this.timeline().scroll, cx));
    let resized = entity.clone();
    let p = p.clone();
    canvas(
        // The scroll bar is laid out after this, and goes by the places set here.
        move |bounds: Bounds<Pixels>, window, _| {
            let margin = px(V::MARGIN);
            let tracks = Bounds::new(point(bounds.origin.x + margin, bounds.origin.y + px(RULER_HEIGHT)), size(bounds.size.width - margin, (bounds.size.height - px(RULER_HEIGHT)).max(px(0.0))));
            scroll_place.set(Bounds::new(tracks.origin, size(tracks.size.width + bar_room, tracks.size.height)));
            if bounds_cell.replace(tracks).size != tracks.size {
                // The view was laid out for another size.
                window.on_next_frame(move |_, cx| drop(resized.update(cx, |_, cx| cx.notify())));
            }
            (window.insert_hitbox(bounds, HitboxBehavior::Normal), tracks)
        },
        move |bounds: Bounds<Pixels>, (hitbox, tracks), window, cx| {
            let _ = entity.update(cx, |this, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| paint_surface(this, bounds, tracks, &p, window, cx));
                let mouse = window.mouse_position();
                let at = this.on_tracks(mouse);
                let over_edge = || hitbox.is_hovered(window) && at.1 >= 0.0 && this.is_edge(at.0, at.1);
                if match this.timeline().drag {
                    Some(Drag::Own(grab)) => this.drags_edge(grab),
                    Some(_) => false,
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
                    MouseButton::Right => this.context_menu(e, window, cx),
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
                    let rests = this.timeline_mut().pointer.replace(e.position) == Some(e.position);
                    if this.timeline().drag.is_some() {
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
pub fn overview<V: VideoWindow>(this: &V, p: &Palette, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let entity = cx.entity().downgrade();
    let place = this.timeline().overview.clone();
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
            for (from, to) in this.left_out() {
                let (from, to) = (x(from.seconds()), x(to.seconds()));
                window.paint_quad(gpui::fill(Bounds::new(point(bounds.origin.x + px(from), bounds.origin.y), size(px(to - from), bounds.size.height)), hsla(LEFT_OUT)));
            }
            let now = x(this.viewer().player.position().seconds());
            window.paint_quad(gpui::fill(Bounds::new(point(bounds.origin.x + px(now - 0.5), bounds.origin.y), size(px(1.0), bounds.size.height)), hsla(p.accent_icon)));
            let view = this.timeline().view;
            let shown = f64::from(f32::from(this.timeline().bounds.get().size.width)) / view.zoom;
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
                    this.timeline_mut().drag = Some(Drag::Overview { hold });
                    this.timeline_move(e.position, cx);
                });
                cx.stop_propagation();
            });
        },
    )
    .size_full();
    div().flex_none().h(px(OVERVIEW_HEIGHT)).bg(hsla(RULER)).scaled_border_t(1.0).border_color(hsla(c::GUTTER)).pl(px(V::HEADER + V::MARGIN)).child(surface)
}

/// The seconds the overview spans: the project with a little room.
pub fn overview_seconds(project: &Project) -> f64 {
    (project.duration().seconds() * 1.05).max(1.0)
}

/// Text on the timeline, on one line.
pub fn text(text: impl Into<SharedString>, at: Point<Pixels>, height: f32, size_: f32, color: Hsla, window: &mut Window, cx: &mut App) {
    let text = text.into();
    let run = TextRun { len: text.len(), font: sharex_ui::fonts::font(Theme::get(cx).font_family), color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size_), &[run], None);
    let _ = line.paint(at, px(height), gpui::TextAlign::Left, None, window, cx);
}

/// `1.6s`, with this many `decimals`.
pub fn seconds_text(seconds: f64, decimals: usize) -> String {
    tr(v::SecondsShort).replace("{0}", &format!("{seconds:.decimals$}"))
}

/// How long a cut is: `0.27s`, `1.6s`, and from a minute on `01:05.20`.
fn cut_label(length: Time) -> String {
    let seconds = length.seconds();
    if seconds >= 60.0 {
        return format_time(length);
    }
    // Single frames count in a short one.
    seconds_text(seconds, if seconds < 1.0 { 2 } else { 1 })
}

/// A clip's place in two: what stays of it, and the `cut` pixels that go at `edge`.
pub fn split_place(place: Bounds<Pixels>, edge: Edge, cut: Pixels) -> (Bounds<Pixels>, Bounds<Pixels>) {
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
pub fn paint_cut_label(length: Time, gone: Bounds<Pixels>, tracks: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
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

/// The ruler over the tracks, the tracks in `tracks`, and the playhead over both.
fn paint_surface<V: VideoWindow>(this: &V, bounds: Bounds<Pixels>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
    let view = this.timeline().view;
    paint_ruler(bounds, tracks.origin.x, &view, this.project().canvas.rate, window, cx);
    window.with_content_mask(Some(gpui::ContentMask { bounds: tracks }), |window| {
        this.paint_tracks(tracks, p, window, cx);
    });
    // What a drag caught on, then the playhead over everything.
    let line = |time: Time, width: f32, color: Rgba8, window: &mut Window| {
        let x = tracks.origin.x + px(view.x(time) - width / 2.0);
        window.paint_quad(gpui::fill(Bounds::new(point(x, bounds.origin.y), size(px(width), bounds.size.height)), hsla(color)));
    };
    if let Some(time) = this.timeline().caught {
        line(time, 1.0, p.status_success, window);
    }
    if let Some(time) = this.hover_time() {
        line(time, 1.0, p.accent_icon.with_alpha(0x90), window);
    }
    let now = this.viewer().player.position();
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

/// The ruler over `bounds`, with the timeline starting at `left`.
fn paint_ruler(bounds: Bounds<Pixels>, left: Pixels, view: &View, rate: FrameRate, window: &mut Window, cx: &mut App) {
    let (step, parts) = layout::ruler_step(view.zoom, rate.frame());
    let ruler = Bounds::new(bounds.origin, size(bounds.size.width, px(RULER_HEIGHT)));
    window.paint_quad(gpui::fill(ruler, hsla(RULER)));
    let first = view.time(f32::from(bounds.left() - left)).max(Time::ZERO).0.div_euclid(step.0);
    let last = view.time(f32::from(bounds.right() - left)).0.div_euclid(step.0);
    let by_frame = step.0 < sharex_video_editor::time::TICKS;
    for n in first..=last {
        let time = Time(n * step.0);
        for part in 0..parts {
            let x = view.x(time + Time(step.0 * part / parts));
            let height = if part == 0 { 9.0 } else { 4.0 };
            let tick = Bounds::new(point(left + px(x), ruler.bottom() - px(height)), size(px(1.0), px(height)));
            window.paint_quad(gpui::fill(tick, hsla(if part == 0 { c::TEXT_DISABLED } else { c::FIELD_BORDER })));
        }
        let frames = by_frame.then(|| rate.frame_at(time) - rate.frame_at(Time(time.0.div_euclid(sharex_video_editor::time::TICKS) * sharex_video_editor::time::TICKS)));
        text(ruler_label(time, frames), point(left + px(view.x(time) + 4.0), bounds.origin.y + px(2.0)), 14.0, 10.0, hsla(c::TEXT_DIM), window, cx);
    }
}

/// The pictures and the sound of `clip` in `inner`, as far as they are in `shown`.
#[allow(clippy::too_many_arguments)]
pub fn paint_media(clip: &Clip, media: &Media, kind: TrackKind, previews: &MediaPreviews, view: &View, inner: Bounds<Pixels>, shown: Bounds<Pixels>, p: &Palette, window: &mut Window) {
    if kind == TrackKind::Visual
        && let Some(strip) = previews.strips.get(&media.path)
    {
        paint_pictures(clip, strip, view, inner, shown, window);
    }
    if let Some(levels) = previews.levels.get(&media.path).filter(|_| media.has_audio && !clip.sound.muted) {
        // Over the pictures only the lower part.
        let (part, alpha) = if kind == TrackKind::Visual { (0.45, 0xB0) } else { (1.0, 0xD0) };
        let height = inner.size.height * part;
        let area = Bounds::new(point(inner.origin.x, inner.bottom() - height), size(inner.size.width, height));
        paint_levels(clip, levels, view, area, shown, p.text.with_alpha(alpha), window);
    }
}

/// The frame of what is selected, with grips where it can be trimmed.
pub fn paint_frame(place: Bounds<Pixels>, radius: Pixels, grips: bool, p: &Palette, window: &mut Window) {
    window.paint_quad(gpui::quad(place, Corners::all(radius), gpui::transparent_black(), Edges::all(px(1.5)), hsla(p.accent_icon), gpui::BorderStyle::Solid));
    if grips && place.size.width > px(24.0) {
        for x in [place.left() + px(3.5), place.right() - px(5.5)] {
            let grip = Bounds::new(point(x, place.center().y - px(8.0)), size(px(2.0), px(16.0)));
            window.paint_quad(gpui::fill(grip, hsla(p.accent_icon)).corner_radii(Corners::all(px(1.0))));
        }
    }
}

/// The clip's pictures side by side, each the one of the time under its middle.
fn paint_pictures(clip: &Clip, strip: &Strip, view: &View, area: Bounds<Pixels>, shown: Bounds<Pixels>, window: &mut Window) {
    let Some((_, aspect)) = strip.at(Time::ZERO) else { return };
    let width = (f32::from(area.size.height) * aspect).max(8.0);
    let first = (f32::from(shown.left() - area.left()) / width).floor().max(0.0) as i64;
    let last = (f32::from(shown.right() - area.left()) / width).ceil() as i64;
    for n in first..last {
        let left = area.left() + px(n as f32 * width);
        let time = clip.start + Time::from_seconds(f64::from((n as f32 + 0.5) * width) / view.zoom);
        let Some((image, _)) = strip.at(clip.source_time(time.min(clip.end()))) else { continue };
        let tile = Bounds::new(point(left, area.top()), size(px(width), area.size.height));
        let _ = window.paint_image(tile, tile, Corners::default(), image.clone(), 0, false);
    }
}

/// The clip's sound as bars, 2 pixels wide.
fn paint_levels(clip: &Clip, levels: &[u8], view: &View, area: Bounds<Pixels>, shown: Bounds<Pixels>, color: Rgba8, window: &mut Window) {
    const BAR: f32 = 2.0;
    let zoom = view.zoom;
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
