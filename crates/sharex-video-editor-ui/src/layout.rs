//! Where everything is on the timeline, in pixels: plain numbers, so the painting, the mouse and the tests agree.

use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::{Id, Project, TrackKind};
use sharex_video_editor::time::{Time, TICKS};

pub const HEADER_WIDTH: f32 = 124.0;
pub const RULER_HEIGHT: f32 = 26.0;
pub const OVERVIEW_HEIGHT: f32 = 22.0;
/// The space above, between and below the tracks. A clip dropped above the first or below the last gets a new track.
pub const GAP: f32 = 4.0;
const VISUAL_HEIGHT: f32 = 58.0;
const SOUND_HEIGHT: f32 = 42.0;
/// How far inside a clip its edge can be grabbed.
const EDGE: f32 = 7.0;
/// How near a dragged edge must come to catch on something.
pub const SNAP: f64 = 9.0;

/// Whether the pointer is still where it was pressed: a press that moves a little is a click.
pub fn is_click(dx: f64, dy: f64) -> bool {
    dx.abs().max(dy.abs()) < 4.0
}

/// Pixels a second.
pub const ZOOMS: (f64, f64) = (0.05, 2000.0);

pub fn track_height(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Visual => VISUAL_HEIGHT,
        TrackKind::Sound => SOUND_HEIGHT,
    }
}

/// The part of the timeline that is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Pixels a second.
    pub zoom: f64,
    /// Pixels from the start of the timeline to the left edge.
    pub scroll: f64,
    /// Pixels from the top of the first track.
    pub scroll_y: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 60.0, scroll: 0.0, scroll_y: 0.0 }
    }
}

impl View {
    pub fn x(&self, time: Time) -> f32 {
        (time.seconds() * self.zoom - self.scroll) as f32
    }

    pub fn time(&self, x: f32) -> Time {
        Time::from_seconds((f64::from(x) + self.scroll) / self.zoom)
    }

    /// Zooms by `factor`, keeping what is at `x` in place.
    pub fn zoom_at(&mut self, factor: f64, x: f32) {
        let time = (f64::from(x) + self.scroll) / self.zoom;
        self.zoom = (self.zoom * factor).clamp(ZOOMS.0, ZOOMS.1);
        self.scroll = (time * self.zoom - f64::from(x)).max(0.0);
    }

    /// Shows all of `duration` in `width`.
    pub fn fit(&mut self, duration: Time, width: f32) {
        let seconds = duration.seconds().max(1.0);
        self.zoom = (f64::from((width - 40.0).max(50.0)) / seconds).clamp(ZOOMS.0, ZOOMS.1);
        self.scroll = 0.0;
    }

    /// Keeps the scrolling within the content, with some room after the end.
    pub fn clamp(&mut self, duration: Time, size: (f32, f32), content_height: f32) {
        let end = duration.seconds() * self.zoom + f64::from(size.0) * 0.5;
        self.scroll = self.scroll.clamp(0.0, (end - f64::from(size.0)).max(0.0));
        self.scroll_y = self.scroll_y.clamp(0.0, (content_height - size.1).max(0.0));
    }

    /// Scrolls so `time` can be seen: by a page when it runs out on the right.
    pub fn follow(&mut self, time: Time, width: f32) {
        let x = self.x(time);
        if x < 0.0 || x > width - 24.0 {
            self.scroll = (time.seconds() * self.zoom - f64::from(width) * 0.1).max(0.0);
        }
    }
}

/// The top and height of each track, from the top of the first.
pub fn rows(project: &Project) -> Vec<(f32, f32)> {
    let mut y = GAP;
    project
        .tracks
        .iter()
        .map(|t| {
            let row = (y, track_height(t.kind));
            y += row.1 + GAP;
            row
        })
        .collect()
}

pub fn content_height(project: &Project) -> f32 {
    rows(project).last().map_or(GAP, |(y, h)| y + h + GAP)
}

/// What is under the pointer on the tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// Above the first track.
    Above,
    /// Below the last one.
    Below,
    Track(usize),
    Clip { clip: Id, edge: Option<Edge> },
}

/// What is at (`x`, `y`) of the tracks' area.
pub fn hit(project: &Project, view: &View, x: f32, y: f32) -> Hit {
    let y = y + view.scroll_y;
    let rows = rows(project);
    let Some(t) = rows.iter().position(|&(top, height)| y < top + height + GAP / 2.0) else { return Hit::Below };
    if y < rows[0].0 - GAP / 2.0 {
        return Hit::Above;
    }
    let track = &project.tracks[t];
    // A clip too short to see is still a few pixels wide to grab.
    let found = track.clips.iter().find(|c| {
        let (from, to) = (view.x(c.start), view.x(c.end()));
        x >= from && x < to.max(from + 3.0)
    });
    match found {
        Some(clip) => {
            let (from, to) = (view.x(clip.start), view.x(clip.end()));
            // The middle third stays for moving.
            let reach = EDGE.min((to - from) / 3.0);
            let edge = if x < from + reach { Some(Edge::Start) } else if x >= to - reach { Some(Edge::End) } else { None };
            Hit::Clip { clip: clip.id, edge }
        }
        None => Hit::Track(t),
    }
}

/// Where the dragged times catch: the nearest of the clips' edges, the playhead and the start to any of `edges`. Gives how
/// far to move, and what they caught on.
pub fn snap(project: &Project, view: &View, playhead: Time, except: &[Id], edges: &[Time]) -> Option<(Time, Time)> {
    let targets = project.tracks.iter().flat_map(|t| &t.clips).filter(|c| !except.contains(&c.id)).flat_map(|c| [c.start, c.end()]).chain([Time::ZERO, playhead]);
    let reach = Time::from_seconds(SNAP / view.zoom);
    let mut best: Option<(Time, Time)> = None;
    for target in targets {
        for &edge in edges {
            let by = target - edge;
            if by.0.abs() <= reach.0 && best.is_none_or(|(b, _)| by.0.abs() < b.0.abs()) {
                best = Some((by, target));
            }
        }
    }
    best
}

/// The ruler's marks: the time between two labels and how many parts it is divided into, so the labels are at least 80
/// pixels apart.
pub fn ruler_step(zoom: f64, frame: Time) -> (Time, i64) {
    let f = frame.0;
    // Frames when zoomed in far, then seconds and minutes.
    let frames = [(1, 1), (2, 2), (5, 5), (10, 5)].map(|(n, parts)| (f * n, parts));
    let seconds = [(1, 5), (2, 4), (5, 5), (10, 5), (30, 6), (60, 6), (120, 4), (300, 5), (600, 5), (1800, 6), (3600, 6), (7200, 4), (18000, 5), (36000, 5)].map(|(s, parts)| (s * TICKS, parts));
    let pixels = |ticks: i64| ticks as f64 / TICKS as f64 * zoom;
    let step = frames.into_iter().filter(|(t, _)| *t < TICKS).chain(seconds).find(|(t, _)| pixels(*t) >= 80.0);
    let (ticks, parts) = step.unwrap_or((36000 * TICKS, 5));
    (Time(ticks), parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_video_editor::model::{Media, MediaKind};

    fn s(v: f64) -> Time {
        Time::from_seconds(v)
    }

    /// Two 4 s clips on the main track under an empty one.
    fn project() -> (Project, [Id; 2]) {
        let mut p = Project::default();
        let m = p.add_media(Media { id: Id(0), path: "a.mp4".into(), kind: MediaKind::Video, width: 16, height: 9, duration: s(4.0), rate: None, has_audio: true, pointer: None });
        let main = p.main_track().unwrap();
        let ids = [0, 1].map(|_| {
            let clip = p.new_clip(m).unwrap();
            let id = clip.id;
            p.insert(main, clip, Time::MAX);
            id
        });
        p.add_track(TrackKind::Visual);
        (p, ids)
    }

    #[test]
    fn the_pointer_finds_clips_and_their_edges() {
        let (p, [a, b]) = project();
        let v = View { zoom: 50.0, scroll: 100.0, scroll_y: 0.0 };
        let y = rows(&p)[1].0 + 10.0;
        // The first clip is from -100 to 100, the second to 300.
        assert_eq!(hit(&p, &v, 50.0, y), Hit::Clip { clip: a, edge: None });
        assert_eq!(hit(&p, &v, 96.0, y), Hit::Clip { clip: a, edge: Some(Edge::End) });
        assert_eq!(hit(&p, &v, 103.0, y), Hit::Clip { clip: b, edge: Some(Edge::Start) });
        assert_eq!(hit(&p, &v, 310.0, y), Hit::Track(1));
        assert_eq!(hit(&p, &v, 50.0, 20.0), Hit::Track(0));
        assert_eq!(hit(&p, &v, 50.0, 0.0), Hit::Above);
        assert_eq!(hit(&p, &v, 50.0, 500.0), Hit::Below);
        // A clip a pixel wide can still be moved.
        let far = View { zoom: 0.25, scroll: 0.0, scroll_y: 0.0 };
        assert!(matches!(hit(&p, &far, 0.5, y), Hit::Clip { edge: None, .. }));
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let mut v = View { zoom: 50.0, scroll: 200.0, scroll_y: 0.0 };
        let before = v.time(120.0);
        v.zoom_at(2.0, 120.0);
        assert!((v.time(120.0) - before).seconds().abs() < 1e-6);
        v.zoom_at(1e9, 0.0);
        assert_eq!(v.zoom, ZOOMS.1);
        v.fit(s(100.0), 1040.0);
        assert_eq!((v.zoom, v.scroll, v.x(s(100.0))), (10.0, 0.0, 1000.0));
    }

    #[test]
    fn edges_catch_on_what_is_near() {
        let (p, [a, b]) = project();
        let v = View { zoom: 100.0, scroll: 0.0, scroll_y: 0.0 };
        assert_eq!(snap(&p, &v, s(20.0), &[b], &[s(4.05)]), Some((s(-0.05), s(4.0))));
        assert_eq!(snap(&p, &v, s(20.0), &[b], &[s(4.5)]), None);
        assert_eq!(snap(&p, &v, s(6.0), &[a, b], &[s(1.0), s(5.95)]), Some((s(0.05), s(6.0))));
    }

    #[test]
    fn ruler_labels_have_room() {
        let frame = s(1.0 / 30.0);
        for zoom in [0.05, 0.3, 1.0, 7.0, 60.0, 400.0, 2000.0] {
            let (step, parts) = ruler_step(zoom, frame);
            assert!(step.seconds() * zoom >= 80.0 || step.seconds() >= 36000.0, "{zoom}");
            assert!(parts >= 1);
        }
        assert_eq!(ruler_step(100.0, frame).0, s(1.0));
        assert_eq!(ruler_step(2000.0, frame).0, s(2.0 / 30.0));
    }
}
