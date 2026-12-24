//! Where everything is on the tracks, in pixels: plain numbers, so the painting, the mouse and the tests agree.

use sharex_audio_editor::edit::Edge;
use sharex_audio_editor::model::{Id, Project};
use sharex_audio_editor::time::{format_time, Time, TICKS};

pub use sharex_media_ui::timeline::{is_click, View, OVERVIEW_HEIGHT, RULER_HEIGHT, SNAP};

/// The heads of the tracks, on their left.
pub const HEAD_WIDTH: f32 = 204.0;
/// The bar at the top of a clip with its name, which it is moved by.
pub const NAME_HEIGHT: f32 = 18.0;
/// The space above, between and below the tracks.
pub const GAP: f32 = 4.0;
/// How low and high tracks can be.
pub const HEIGHTS: (f32, f32) = (56.0, 260.0);
pub const USUAL_HEIGHT: f32 = 104.0;
/// The nearest the timeline zooms in, in pixels a second: single samples are far apart.
pub const NEAREST: f64 = 1_000_000.0;
/// How far inside a clip its ends can be grabbed.
const EDGE: f32 = 6.0;
/// How far from its middle the handle of a fade can be grabbed, and how far that is under the name.
const HANDLE: f32 = 7.0;
pub const HANDLE_TOP: f32 = 7.0;

/// The top of track `index`, from the top of what is scrolled.
pub fn top(index: usize, height: f32) -> f32 {
    GAP + index as f32 * (height + GAP)
}

pub fn content_height(tracks: usize, height: f32) -> f32 {
    top(tracks, height)
}

/// The track at a height, or the nearest one.
pub fn nearest_track(y: f32, height: f32, tracks: usize) -> usize {
    (((y - GAP / 2.0) / (height + GAP)).floor().max(0.0) as usize).min(tracks.saturating_sub(1))
}

/// The part of a clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Name,
    Body,
    Edge(Edge),
    /// The handle that says how long a fade is.
    Fade(Edge),
}

/// What is under the pointer on the tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Track(usize),
    Clip { track: usize, clip: Id, part: Part },
    Below,
}

/// What is at (`x`, `y`) of the tracks' area.
pub fn hit(project: &Project, view: &View, height: f32, x: f32, y: f32) -> Hit {
    let y = y + view.scroll_y;
    let index = ((y - GAP / 2.0) / (height + GAP)).floor().max(0.0) as usize;
    let Some(track) = project.tracks.get(index) else { return Hit::Below };
    let down = y - top(index, height);
    // The handles of a short fade reach out of the clip a little.
    let place = |time: Time| view.x(time);
    for clip in &track.clips {
        let (from, to) = (place(clip.start), place(clip.end()));
        // A clip too narrow has no room for them.
        if to - from < 40.0 || (down - NAME_HEIGHT - HANDLE_TOP).abs() > HANDLE {
            continue;
        }
        for (edge, at) in fade_handles(clip, view) {
            if (x - at).abs() <= HANDLE {
                return Hit::Clip { track: index, clip: clip.id, part: Part::Fade(edge) };
            }
        }
    }
    // One too short to see is still a few pixels wide to grab.
    let Some(clip) = track.clips.iter().find(|c| x >= place(c.start) && x < place(c.end()).max(place(c.start) + 3.0)) else { return Hit::Track(index) };
    let (from, to) = (place(clip.start), place(clip.end()));
    let reach = EDGE.min((to - from) / 4.0);
    let part = if x < from + reach {
        Part::Edge(Edge::Start)
    } else if x >= to - reach {
        Part::Edge(Edge::End)
    } else if down < NAME_HEIGHT {
        Part::Name
    } else {
        Part::Body
    };
    Hit::Clip { track: index, clip: clip.id, part }
}

/// Where the handles of a clip's fades are. Without a fade they are just inside its corners.
pub fn fade_handles(clip: &sharex_audio_editor::model::Clip, view: &View) -> [(Edge, f32); 2] {
    let inside = EDGE + HANDLE + 1.0;
    let (from, to) = (view.x(clip.start), view.x(clip.end()));
    let start = view.x(clip.start + clip.fade_in).max(from + inside);
    let end = view.x(clip.end() - clip.fade_out).min(to - inside);
    [(Edge::Start, start), (Edge::End, end)]
}

/// Where the dragged times catch: the nearest of the clips' ends, the markers, the playhead and the start to any of
/// `edges`. Gives how far to move, and what they caught on.
pub fn snap(project: &Project, view: &View, playhead: Option<Time>, except: &[Id], edges: &[Time]) -> Option<(Time, Time)> {
    let clips = project.clips().filter(|c| !except.contains(&c.id)).flat_map(|c| [c.start, c.end()]);
    let markers = project.markers.iter().filter(|m| !except.contains(&m.id)).map(|m| m.time);
    let reach = Time::from_seconds(SNAP / view.zoom);
    clips
        .chain(markers)
        .chain(playhead)
        .chain([Time::ZERO])
        .flat_map(|target| edges.iter().map(move |&edge| (target - edge, target)))
        .filter(|(by, _)| by.0.abs() <= reach.0)
        .min_by_key(|(by, _)| by.0.abs())
}

/// The ruler's marks: the time between two labels, at least 80 pixels, and how many parts it is divided into.
pub fn ruler_step(zoom: f64) -> (Time, i64) {
    const BELOW: [(i64, i64); 15] = [
        (10, 5), (20, 4), (50, 5), (100, 5), (200, 4), (500, 5), (1_000, 5), (2_000, 4), (5_000, 5), (10_000, 5), (20_000, 4), (50_000, 5), (100_000, 5), (200_000, 4), (500_000, 5),
    ];
    let below = BELOW.into_iter().map(|(micros, parts)| (Time(micros * TICKS / 1_000_000), parts)).find(|(t, _)| t.seconds() * zoom >= 80.0);
    below.unwrap_or_else(|| sharex_media_ui::timeline::ruler_step(zoom, Time(TICKS)))
}

/// A time on the ruler, with as many decimals as its marks need.
pub fn ruler_label(time: Time, step: Time) -> String {
    let full = format_time(time);
    let whole = full.split_once('.').map_or(full.as_str(), |(whole, _)| whole);
    let decimals = if step.0 >= TICKS { 0 } else if step.0 >= TICKS / 10 { 1 } else if step.0 >= TICKS / 100 { 2 } else if step.0 >= TICKS / 1000 { 3 } else { 5 };
    if decimals == 0 {
        return whole.to_owned();
    }
    let scale = 10i64.pow(decimals);
    let part = i128::from(time.0.rem_euclid(TICKS)) * i128::from(scale) / i128::from(TICKS);
    format!("{whole}.{part:0width$}", width = decimals as usize)
}

/// A time to the millisecond.
pub fn exact_time(time: Time) -> String {
    ruler_label(time, Time(TICKS / 1000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_audio_editor::model::Source;

    fn s(v: f64) -> Time {
        Time::from_seconds(v)
    }

    /// A 4 s clip at 1 s on the first of two tracks.
    fn project() -> (Project, Id) {
        let mut p = Project::default();
        let source = p.add_source(Source { id: Id(0), path: "a.wav".into(), duration: s(4.0), channels: 2 });
        let track = p.add_track(String::new());
        p.add_track(String::new());
        let clip = p.new_clip(source).unwrap();
        let id = clip.id;
        p.insert(track, clip, s(1.0));
        (p, id)
    }

    #[test]
    fn the_pointer_finds_the_parts_of_a_clip() {
        let (mut p, clip) = project();
        let v = View { zoom: 100.0, ..View::default() };
        let part = |p: &Project, x: f32, y: f32| match hit(p, &v, 100.0, x, y) {
            Hit::Clip { track: 0, clip: c, part } if c == clip => Some(part),
            _ => None,
        };
        let name = GAP + 5.0;
        let handle = GAP + NAME_HEIGHT + HANDLE_TOP;
        assert_eq!(part(&p, 300.0, name), Some(Part::Name));
        assert_eq!(part(&p, 300.0, 60.0), Some(Part::Body));
        assert_eq!(part(&p, 102.0, 60.0), Some(Part::Edge(Edge::Start)));
        assert_eq!(part(&p, 498.0, name), Some(Part::Edge(Edge::End)));
        assert_eq!(part(&p, 115.0, handle), Some(Part::Fade(Edge::Start)));
        p.clip_mut(clip).unwrap().fade_out = s(1.0);
        assert_eq!(part(&p, 400.0, handle), Some(Part::Fade(Edge::End)));
        assert_eq!(part(&p, 50.0, 60.0), None);
        assert_eq!(hit(&p, &v, 100.0, 50.0, 60.0), Hit::Track(0));
        assert_eq!(hit(&p, &v, 100.0, 300.0, 150.0), Hit::Track(1));
        assert_eq!(hit(&p, &v, 100.0, 300.0, 250.0), Hit::Below);
        assert_eq!((nearest_track(-50.0, 100.0, 2), nearest_track(150.0, 100.0, 2), nearest_track(900.0, 100.0, 2)), (0, 1, 1));
    }

    #[test]
    fn edges_catch_on_what_is_near() {
        let (mut p, clip) = project();
        let marker = p.add_marker(s(3.0));
        let v = View { zoom: 100.0, ..View::default() };
        assert_eq!(snap(&p, &v, None, &[], &[s(4.95)]), Some((s(0.05), s(5.0))));
        assert_eq!(snap(&p, &v, None, &[clip], &[s(4.95)]), None);
        assert_eq!(snap(&p, &v, None, &[], &[s(3.04)]), Some((s(-0.04), s(3.0))));
        assert_eq!(snap(&p, &v, None, &[marker], &[s(3.04)]), None);
        assert_eq!(snap(&p, &v, Some(s(3.05)), &[], &[s(3.04)]), Some((s(0.01), s(3.05))));
    }

    #[test]
    fn the_ruler_goes_down_to_samples() {
        for zoom in [0.05, 1.0, 60.0, 400.0, 30_000.0, NEAREST] {
            let (step, parts) = ruler_step(zoom);
            assert!((step.seconds() * zoom >= 79.9 || step.seconds() >= 36_000.0) && parts > 1, "{zoom}: {step:?}");
        }
        assert_eq!(ruler_label(s(65.0), s(1.0)), "01:05");
        assert_eq!(ruler_label(s(1.5), s(0.5)), "00:01.5");
        assert_eq!(ruler_label(s(1.25), s(0.05)), "00:01.25");
        assert_eq!(ruler_label(s(0.0012), s(0.0001)), "00:00.00120");
        assert_eq!(exact_time(s(3.0205)), "00:03.020");
    }
}
