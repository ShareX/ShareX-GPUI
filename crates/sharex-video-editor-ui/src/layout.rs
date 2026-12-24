//! Where everything is on the timeline, in pixels: plain numbers, so the painting, the mouse and the tests agree.

use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::{Id, Project, TrackKind};
use sharex_video_editor::time::Time;

pub use sharex_media_ui::timeline::{is_click, View, OVERVIEW_HEIGHT, RULER_HEIGHT, SNAP};

pub const HEADER_WIDTH: f32 = 124.0;
/// The space above, between and below the tracks. A clip dropped above the first or below the last gets a new track.
pub const GAP: f32 = 4.0;
const VISUAL_HEIGHT: f32 = 58.0;
const SOUND_HEIGHT: f32 = 42.0;
/// How far inside a clip its edge can be grabbed.
const EDGE: f32 = 7.0;

pub fn track_height(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Visual => VISUAL_HEIGHT,
        TrackKind::Sound => SOUND_HEIGHT,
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
        let v = View { zoom: 50.0, scroll: 100.0, ..View::default() };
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
        let far = View { zoom: 0.25, scroll: 0.0, ..View::default() };
        assert!(matches!(hit(&p, &far, 0.5, y), Hit::Clip { edge: None, .. }));
    }

    #[test]
    fn edges_catch_on_what_is_near() {
        let (p, [a, b]) = project();
        let v = View { zoom: 100.0, scroll: 0.0, ..View::default() };
        assert_eq!(snap(&p, &v, s(20.0), &[b], &[s(4.05)]), Some((s(-0.05), s(4.0))));
        assert_eq!(snap(&p, &v, s(20.0), &[b], &[s(4.5)]), None);
        assert_eq!(snap(&p, &v, s(6.0), &[a, b], &[s(1.0), s(5.95)]), Some((s(0.05), s(6.0))));
    }
}
