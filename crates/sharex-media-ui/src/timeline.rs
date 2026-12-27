//! What every timeline has: the part of it that is shown, its ruler's marks, and what is drawn on it.

use gpui::component::scroll::ScrollbarHandle;
use gpui::{point, px, size, App, Bounds, Hsla, Pixels, Point, SharedString, TextRun, Window};
use sharex_l10n::{tr, video_editor as v};
use sharex_media::time::{Time, TICKS};
use sharex_theme::Rgba8;
use sharex_ui::Theme;
use std::cell::Cell;
use std::rc::Rc;

pub const RULER_HEIGHT: f32 = 26.0;
pub const OVERVIEW_HEIGHT: f32 = 22.0;
/// A track under its clips, and the ruler.
pub const LANE: Rgba8 = Rgba8::rgb(0x2D2D2D);
pub const RULER: Rgba8 = Rgba8::rgb(0x2C2C2C);
/// How near a dragged edge must come to catch on something.
pub const SNAP: f64 = 9.0;

/// Whether the pointer is still where it was pressed: a press that moves a little is a click.
pub fn is_click(dx: f64, dy: f64) -> bool {
    dx.abs().max(dy.abs()) < 4.0
}

/// The farthest a timeline zooms out, in pixels a second.
pub const LEAST_ZOOM: f64 = 0.05;

/// The part of the timeline that is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Pixels a second.
    pub zoom: f64,
    /// Pixels from the start of the timeline to the left edge.
    pub scroll: f64,
    /// Pixels from the top of the first track.
    pub scroll_y: f32,
    /// The nearest it zooms in, in pixels a second.
    pub most: f64,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 60.0, scroll: 0.0, scroll_y: 0.0, most: 2000.0 }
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
        self.zoom = (self.zoom * factor).clamp(LEAST_ZOOM, self.most);
        self.scroll = (time * self.zoom - f64::from(x)).max(0.0);
    }

    /// Shows all of `duration` in `width`.
    pub fn fit(&mut self, duration: Time, width: f32) {
        let seconds = duration.seconds().max(1.0);
        self.zoom = (f64::from((width - 40.0).max(50.0)) / seconds).clamp(LEAST_ZOOM, self.most);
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

/// The tracks as their scroll bar sees them.
#[derive(Clone, Default)]
pub struct TracksScroll {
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

/// Text on the timeline, on one line.
pub fn text(text: impl Into<SharedString>, at: Point<Pixels>, height: f32, size_: f32, color: Hsla, window: &mut Window, cx: &mut App) {
    let text = text.into();
    let run = TextRun { len: text.len(), font: sharex_ui::fonts::font(Theme::get(cx).font_family), color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size_), &[run], None);
    let _ = line.paint(at, px(height), gpui::TextAlign::Left, None, window, cx);
}

/// `1.6s`, with this many `decimals`, in the region's number format.
pub fn seconds_text(seconds: f64, decimals: u32) -> String {
    tr(v::SecondsShort).replace("{0}", &sharex_core::locale::decimal(seconds, decimals))
}

/// The head of the playhead over a ruler: a marker that points at its line, whose foot is `at`.
pub fn paint_playhead(at: Point<Pixels>, color: Hsla, window: &mut Window) {
    let top = at.y - px(15.0);
    let mut head = gpui::PathBuilder::fill();
    head.add_polygon(&[(-5.5, 0.0), (5.5, 0.0), (5.5, 8.0), (0.0, 14.0), (-5.5, 8.0)].map(|(dx, dy)| point(at.x + px(dx), top + px(dy))), true);
    if let Ok(head) = head.build() {
        window.paint_path(head, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: f64) -> Time {
        Time::from_seconds(v)
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let mut v = View { zoom: 50.0, scroll: 200.0, ..View::default() };
        let before = v.time(120.0);
        v.zoom_at(2.0, 120.0);
        assert!((v.time(120.0) - before).seconds().abs() < 1e-6);
        v.zoom_at(1e9, 0.0);
        assert_eq!(v.zoom, v.most);
        v.fit(s(100.0), 1040.0);
        assert_eq!((v.zoom, v.scroll, v.x(s(100.0))), (10.0, 0.0, 1000.0));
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
