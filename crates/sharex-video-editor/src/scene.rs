//! What is where on the canvas at a moment: plain numbers from the project, which the compositor draws and the window
//! finds clicks and puts handles by.

use crate::model::{Clip, Content, Id, MediaKind, Project, Shape, ShapeKind, Side, Track, TrackKind, Transition, TransitionKind, Zoom, ZOOMS};
use crate::time::Time;

/// The canvas height that text and shapes are laid out for, in pixels; they are then drawn at any size.
pub(crate) const LAYOUT_HEIGHT: f64 = 1080.0;

/// The room for a shape's shadow on each side.
const SHADOW_ROOM: f64 = 0.015;

/// How far inside its picture a shape begins: the room for its shadow, and for the round end of a line.
pub fn shape_margin(s: &Shape) -> f64 {
    let end = if s.kind.is_line() { s.stroke / 2.0 } else { 0.0 };
    end + if s.shadow { SHADOW_ROOM } else { 0.0 }
}

/// How much larger a shape's picture is than the shape: room for a line's ends, an arrow's head and the shadow. A box's own
/// line is drawn inside it.
pub fn shape_room(s: &Shape) -> f64 {
    let line = match s.kind {
        ShapeKind::Rectangle | ShapeKind::Ellipse => 0.0,
        ShapeKind::Line => 1.0,
        // Its head is wider than its line.
        ShapeKind::Arrow => 5.0,
    };
    s.stroke * line + if s.shadow { SHADOW_ROOM * 2.0 } else { 0.0 }
}

/// A clip's size at scale 1, in canvas heights.
pub(crate) fn natural_size(project: &Project, clip: &Clip) -> Option<(f64, f64)> {
    let canvas = &project.canvas;
    let aspect = f64::from(canvas.width) / f64::from(canvas.height.max(1));
    Some(match &clip.content {
        Content::Media(_) => {
            let media = project.media_of(clip).filter(|m| m.kind != MediaKind::Audio)?;
            let crop = clip.placement.crop.valid();
            let (w, h) = (f64::from(media.width.max(1)) * (1.0 - crop.left - crop.right), f64::from(media.height.max(1)) * (1.0 - crop.top - crop.bottom));
            let fit = (aspect / w).min(1.0 / h);
            (w * fit, h * fit)
        }
        Content::Text(t) => {
            let (w, h) = crate::drawing::text_size(t);
            (f64::from(w) / LAYOUT_HEIGHT, f64::from(h) / LAYOUT_HEIGHT)
        }
        Content::Shape(s) => {
            let room = shape_room(s);
            if s.kind.is_line() { (s.width + room, room) } else { (s.width + room, s.height + room) }
        }
        Content::Region(r) => (r.width, r.height),
        Content::Zoom(_) => return None,
    })
}

/// Which part of everything below a zoom shows: how much larger, and the canvas point (0 to 1) that is in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}

impl Default for View {
    fn default() -> Self {
        Self { scale: 1.0, x: 0.5, y: 0.5 }
    }
}

impl View {
    /// Where a point of the canvas (0 to 1) is seen.
    pub fn apply(&self, (x, y): (f64, f64)) -> (f64, f64) {
        ((x - self.x) * self.scale + 0.5, (y - self.y) * self.scale + 0.5)
    }

    /// This view of what `inner` shows.
    fn over(self, inner: View) -> View {
        // A point p is seen by `inner` at (p - i) * si + 0.5, and then by this one.
        View { scale: self.scale * inner.scale, x: inner.x + (self.x - 0.5) / inner.scale, y: inner.y + (self.y - 0.5) / inner.scale }
    }
}

/// Goes from 0 to 1 slowly at both ends.
pub(crate) fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

impl Zoom {
    /// What it shows `at` after its start, over `length`.
    pub fn view(&self, at: Time, length: Time) -> View {
        // Both moves fit in a short clip.
        let ease_time = self.ease.seconds().min(length.seconds() / 2.0).max(1e-6);
        let part = ease(at.seconds() / ease_time) * ease((length - at).seconds() / ease_time);
        // Growing by equal factors looks even.
        let scale = self.amount.clamp(ZOOMS.0, ZOOMS.1).powf(part);
        // The canvas's edge never comes into view.
        let least = 0.5 / scale;
        View { scale, x: self.x.clamp(least, 1.0 - least), y: self.y.clamp(least, 1.0 - least) }
    }
}

/// Which side of a moving line shows: the points of the canvas (0 to 1) whose distance along `direction` is under `edge`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reveal {
    pub direction: (f64, f64),
    pub edge: f64,
}

/// One clip on the canvas.
#[derive(Clone, Debug)]
pub struct Item<'a> {
    pub track: usize,
    pub clip: &'a Clip,
    /// The timeline's time its content is at: past its end while the next clip comes in.
    pub time: Time,
    /// Its middle and size in output pixels, before it is turned.
    pub center: (f64, f64),
    pub size: (f64, f64),
    pub rotation: f64,
    pub opacity: f64,
    pub reveal: Option<Reveal>,
    /// How much larger a zoom shows it.
    pub view: f64,
    /// The output pixels of what is as large as the canvas's height at scale 1.
    pub unit: f64,
}

/// What a transition does to a clip when it is `part` done.
struct Effect {
    /// In canvas widths and heights.
    offset: (f64, f64),
    scale: f64,
    opacity: f64,
    reveal: Option<Reveal>,
}

const STILL: Effect = Effect { offset: (0.0, 0.0), scale: 1.0, opacity: 1.0, reveal: None };

fn coming(t: &Transition, part: f64) -> Effect {
    let e = ease(part);
    let (dx, dy) = t.from.direction();
    match t.kind {
        TransitionKind::Fade => Effect { opacity: e, ..STILL },
        TransitionKind::Slide | TransitionKind::Push => Effect { offset: (dx * (1.0 - e), dy * (1.0 - e)), ..STILL },
        TransitionKind::Wipe => {
            // The line runs from the side it comes from to the other: along (-dx, -dy), measured from that side.
            let start = match t.from {
                Side::Left | Side::Top => 0.0,
                Side::Right | Side::Bottom => -1.0,
            };
            Effect { reveal: Some(Reveal { direction: (-dx, -dy), edge: start + e }), ..STILL }
        }
        TransitionKind::Grow => Effect { scale: 0.6 + 0.4 * e, opacity: ease(part * 1.6), ..STILL },
    }
}

/// What the clip before does while the next one comes in.
fn leaving(t: &Transition, part: f64) -> Effect {
    let (dx, dy) = t.from.direction();
    let e = ease(part);
    match t.kind {
        TransitionKind::Push => Effect { offset: (-dx * e, -dy * e), ..STILL },
        _ => STILL,
    }
}

/// Where a point of a clip's media (0 to 1 across and down the whole of it) is on the canvas (0 to 1), before any zoom.
/// `None` where a crop cuts it off.
pub fn media_point(project: &Project, clip: &Clip, (u, v): (f64, f64)) -> Option<(f64, f64)> {
    let (w, h) = natural_size(project, clip)?;
    let (p, crop) = (&clip.placement, clip.placement.crop.valid());
    let axis = |at: f64, from: f64, to: f64, flip: bool| {
        let part = (at - from) / (1.0 - from - to);
        (0.0..=1.0).contains(&part).then_some(if flip { 0.5 - part } else { part - 0.5 })
    };
    let (dx, dy) = (axis(u, crop.left, crop.right, p.flip_x)? * w * p.scale, axis(v, crop.top, crop.bottom, p.flip_y)? * h * p.scale);
    let (sin, cos) = p.rotation.to_radians().sin_cos();
    let aspect = f64::from(project.canvas.width) / f64::from(project.canvas.height.max(1));
    Some((0.5 + p.x + (dx * cos - dy * sin) / aspect, 0.5 + p.y + dx * sin + dy * cos))
}

/// Where the pointer of the recording under track `above` is on the canvas, its moves smoothed over `width` seconds.
fn pointer_below(project: &Project, above: usize, time: Time, width: f64) -> Option<(f64, f64)> {
    project.tracks[above + 1..].iter().filter(|t| t.kind == TrackKind::Visual && !t.hidden).find_map(|t| {
        let clip = t.clip_at(time)?;
        let track = project.media_of(clip)?.pointer.as_ref()?;
        let speed = clip.source().map_or(1.0, |s| s.speed);
        let (u, v) = track.smoothed(clip.source_time(time), width * speed)?;
        media_point(project, clip, (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
    })
}

/// What the zoom on track `track` has in its middle at `time`: the pointer below it when it follows one.
pub fn zoom_center(project: &Project, track: usize, zoom: &Zoom, time: Time) -> (f64, f64) {
    zoom.follow.then(|| pointer_below(project, track, time, 1.6)).flatten().unwrap_or((zoom.x, zoom.y))
}

/// How long clip `index` really takes to come in, and to go when no clip follows. In a clip too short for both they share
/// it, so it is in before it goes.
pub fn transition_lengths(track: &Track, index: usize) -> (Time, Time) {
    let clip = &track.clips[index];
    let length = |t: &Option<Transition>| t.map_or(Time::ZERO, |t| t.length.min(clip.length).max(Time::ZERO));
    let (entry, exit) = (length(&clip.entry), if track.after(index).is_none() { length(&clip.exit) } else { Time::ZERO });
    let both = entry + exit;
    if both <= clip.length {
        return (entry, exit);
    }
    let entry = entry.scale(clip.length.seconds() / both.seconds());
    (entry, clip.length - entry)
}

/// The clips on the canvas at `time`, the lowest first, for a picture of `size` pixels. `bypass` is a zoom to leave out,
/// as the window does while it is being set.
pub fn items<'a>(project: &'a Project, time: Time, size: (f64, f64), bypass: Option<Id>) -> Vec<Item<'a>> {
    let mut made = Vec::new();
    // From the top down, as a zoom shows only what is below it.
    let mut view = View::default();
    for (t, track) in project.tracks.iter().enumerate() {
        if track.kind != TrackKind::Visual || track.hidden {
            continue;
        }
        let Some(index) = track.clips.iter().position(|c| c.contains(time)) else { continue };
        let clip = &track.clips[index];
        if let Content::Zoom(zoom) = &clip.content {
            if bypass != Some(clip.id) {
                let (x, y) = zoom_center(project, t, zoom, time);
                view = view.over(Zoom { x, y, ..*zoom }.view(time - clip.start, clip.length));
            }
            continue;
        }
        let at = time - clip.start;
        let (entry_length, exit_length) = transition_lengths(track, index);
        let left = clip.end() - time;
        let mut effect = STILL;
        if let Some(entry) = clip.entry.as_ref().filter(|_| at < entry_length) {
            let part = at.seconds() / entry_length.seconds();
            effect = coming(entry, part);
            if let Some(before) = track.before(index)
                && let Some(item) = item(project, t, before, time, size, view, &leaving(entry, part))
            {
                made.push((t, 0, item));
            }
        } else if let Some(exit) = clip.exit.as_ref().filter(|_| left < exit_length) {
            effect = coming(exit, left.seconds() / exit_length.seconds());
        }
        if let Some(item) = item(project, t, clip, time, size, view, &effect) {
            made.push((t, 1, item));
        }
    }
    // The lowest track first, and on one track the clip that goes before the one that comes.
    made.sort_by_key(|(t, order, _)| (std::cmp::Reverse(*t), *order));
    made.into_iter().map(|(_, _, item)| item).collect()
}

fn item<'a>(project: &Project, track: usize, clip: &'a Clip, time: Time, size: (f64, f64), view: View, effect: &Effect) -> Option<Item<'a>> {
    let (w, h) = natural_size(project, clip)?;
    let p = &clip.placement;
    let (x, y) = view.apply((0.5 + p.x + effect.offset.0, 0.5 + p.y + effect.offset.1));
    let scale = p.scale * effect.scale * view.scale;
    // A size below nothing, or without end, is a damaged project's: there is nothing to show.
    if ![w, h].iter().all(|v| (0.0..f64::INFINITY).contains(&(v * scale * size.1))) {
        return None;
    }
    Some(Item {
        track,
        clip,
        time,
        center: (x * size.0, y * size.1),
        size: (w * scale * size.1, h * scale * size.1),
        rotation: p.rotation,
        opacity: (p.opacity * effect.opacity).clamp(0.0, 1.0),
        reveal: effect.reveal,
        view: view.scale,
        unit: scale * size.1,
    })
}

/// The topmost clip at `point` of the canvas (0 to 1), locked tracks left out.
pub fn hit_test(project: &Project, time: Time, point: (f64, f64), bypass: Option<Id>) -> Option<Id> {
    let canvas = (f64::from(project.canvas.width), f64::from(project.canvas.height));
    items(project, time, canvas, bypass).into_iter().rev().find_map(|item| {
        let (dx, dy) = (point.0 * canvas.0 - item.center.0, point.1 * canvas.1 - item.center.1);
        let (sin, cos) = item.rotation.to_radians().sin_cos();
        let (along, across) = (dx * cos + dy * sin, dy * cos - dx * sin);
        // Something thin is still a few pixels to click.
        let reach = |v: f64| (v / 2.0).max(canvas.1 * 0.012);
        let inside = along.abs() <= reach(item.size.0) && across.abs() <= reach(item.size.1);
        (inside && !project.tracks[item.track].locked && item.clip.contains(time)).then_some(item.clip.id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Region;

    fn s(v: f64) -> Time {
        Time::from_seconds(v)
    }

    /// Two regions of a quarter of the canvas's height, one after the other for 2 s each on a track.
    fn project() -> Project {
        let mut p = Project::default();
        (p.canvas.width, p.canvas.height) = (200, 100);
        let track = p.add_track(TrackKind::Visual);
        for _ in 0..2 {
            let id = p.new_id();
            let clip = Clip::new(id, s(2.0), Content::Region(Region { width: 0.25, height: 0.25, ..Default::default() }));
            p.insert(track, clip, s(100.0));
        }
        let t = &mut p.tracks[0];
        (t.clips[0].start, t.clips[1].start) = (Time::ZERO, s(2.0));
        p
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn clips_keep_their_place_at_any_size() {
        let p = project();
        for scale in [0.5, 1.0, 7.0] {
            let v = items(&p, s(1.0), (200.0 * scale, 100.0 * scale), None);
            assert_eq!(v.len(), 1);
            assert!(close(v[0].center, (100.0 * scale, 50.0 * scale)) && close(v[0].size, (25.0 * scale, 25.0 * scale)));
        }
        assert!(items(&p, s(9.0), (200.0, 100.0), None).is_empty());
    }

    #[test]
    fn a_transition_brings_one_clip_in_over_the_other() {
        let mut p = project();
        p.tracks[0].clips[1].entry = Some(Transition { kind: TransitionKind::Push, from: Side::Right, length: s(1.0) });
        let v = items(&p, s(2.5), (200.0, 100.0), None);
        assert_eq!(v.iter().map(|i| i.clip.id).collect::<Vec<_>>(), [p.tracks[0].clips[0].id, p.tracks[0].clips[1].id]);
        // Halfway: one half a canvas to the left, the other half a canvas to the right.
        assert!(close(v[0].center, (0.0, 50.0)) && close(v[1].center, (200.0, 50.0)));
        assert_eq!(items(&p, s(3.1), (200.0, 100.0), None).len(), 1);
        // Without a neighbour it comes in alone; a wipe from the left uncovers what is on the left first.
        p.tracks[0].clips[0].entry = Some(Transition { kind: TransitionKind::Wipe, from: Side::Left, length: s(1.0) });
        let v = items(&p, s(0.5), (200.0, 100.0), None);
        assert_eq!((v.len(), v[0].reveal), (1, Some(Reveal { direction: (1.0, 0.0), edge: 0.5 })));
        // It goes only when nothing follows.
        let fade = Some(Transition { length: s(1.0), ..Default::default() });
        (p.tracks[0].clips[0].exit, p.tracks[0].clips[1].exit) = (fade, fade);
        assert_eq!(items(&p, s(1.5), (200.0, 100.0), None)[0].opacity, 1.0);
        assert!((items(&p, s(3.5), (200.0, 100.0), None)[0].opacity - 0.5).abs() < 1e-6);
        // Too short for both, it comes in for half of it and goes for the other: never from all there to nearly gone.
        p.tracks[0].clips.remove(0);
        let clip = &mut p.tracks[0].clips[0];
        (clip.start, clip.length, clip.entry) = (Time::ZERO, s(1.0), fade);
        assert_eq!(transition_lengths(&p.tracks[0], 0), (s(0.5), s(0.5)));
        let opacity = |t: f64| items(&p, s(t), (200.0, 100.0), None)[0].opacity;
        assert!(opacity(0.499) > 0.99 && opacity(0.501) > 0.99 && (opacity(0.25) - 0.5).abs() < 1e-6 && (opacity(0.75) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_zoom_moves_in_on_what_is_below_it() {
        let mut p = project();
        let top = p.add_track(TrackKind::Visual);
        let id = p.new_id();
        let zoom = Zoom { amount: 2.0, x: 0.6, y: 0.5, ease: s(0.5), follow: false };
        p.insert(top, Clip::new(id, s(4.0), Content::Zoom(zoom)), Time::ZERO);
        let at = |t: f64, bypass| items(&p, s(t), (200.0, 100.0), bypass)[0].clone();
        assert!(close(at(0.0, None).size, (25.0, 25.0)));
        // The canvas's 0.6 is in the middle, so its middle is 0.1 x 2 to the left.
        let full = at(1.0, None);
        assert!(close(full.center, (60.0, 50.0)) && close(full.size, (50.0, 50.0)), "{full:?}");
        assert!(close(at(1.0, Some(id)).size, (25.0, 25.0)));
        // A corner can't be put in the middle: the edge would show.
        let v = Zoom { x: 1.0, y: 0.0, ..zoom }.view(s(2.0), s(4.0));
        assert!(close(v.apply((1.0, 0.0)), (1.0, 0.0)), "{v:?}");
        // One zoom over another.
        let a = View { scale: 2.0, x: 0.3, y: 0.5 };
        let b = View { scale: 3.0, x: 0.6, y: 0.4 };
        assert!(close(b.over(a).apply((0.2, 0.7)), b.apply(a.apply((0.2, 0.7)))));
    }

    #[test]
    fn clicks_find_turned_clips() {
        let mut p = project();
        let id = p.tracks[0].clips[0].id;
        p.tracks[0].clips[0].content = Content::Region(Region { width: 1.0, height: 0.1, ..Default::default() });
        assert_eq!(hit_test(&p, s(1.0), (0.7, 0.5), None), Some(id));
        assert_eq!(hit_test(&p, s(1.0), (0.5, 0.8), None), None);
        p.tracks[0].clips[0].placement.rotation = 90.0;
        assert_eq!(hit_test(&p, s(1.0), (0.7, 0.5), None), None);
        assert_eq!(hit_test(&p, s(1.0), (0.5, 0.8), None), Some(id));
        p.tracks[0].locked = true;
        assert_eq!(hit_test(&p, s(1.0), (0.5, 0.8), None), None);
    }
}
