//! Mouse highlighter (`ShareX.Tools/Tools/MouseHighlighter`): circles or ripples where the mouse buttons are pressed,
//! drawn over every monitor while it is on. This is the options (`MouseHighlighterOptions`), the effects' state
//! (`MouseHighlighterService`: presses, releases, fading) and their drawing (`MouseHighlighterOverlayWindow.Draw`).
//! The mouse hook and the click-through windows are platform code ([`crate::sys`]); the app runs the frames.
//!
//! Positions and sizes are in physical desktop pixels, as in the C# service.

use sharex_imaging::effects::skia::{blur_pixmap, blur_reach};

pub use crate::ruler::Rect;
pub use crate::sys::mouse_highlighter::{MouseInput, Overlay, RawButtonEvent, AVAILABLE, INPUT_CAPACITY};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

/// `MouseHighlightMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Circle,
    #[default]
    Ripple,
}

/// `MouseHighlightButton`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

impl Button {
    pub const ALL: [Button; 3] = [Button::Primary, Button::Secondary, Button::Middle];

    fn index(self) -> usize {
        self as usize
    }
}

/// `MouseHighlighterOptions`, colors as RGBA.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub mode: Mode,
    pub highlight_primary_clicks: bool,
    pub primary_color: [u8; 4],
    pub show_primary_release_crosshairs: bool,
    pub highlight_secondary_clicks: bool,
    pub secondary_color: [u8; 4],
    pub show_secondary_release_crosshairs: bool,
    pub highlight_middle_clicks: bool,
    pub middle_color: [u8; 4],
    pub show_middle_release_crosshairs: bool,
    pub always_color: [u8; 4],
    pub radius: i32,
    pub fade_delay: i32,
    pub fade_duration: i32,
    pub ripple_size: i32,
    pub ripple_intensity: f64,
    pub ripple_duration: i32,
    pub follow_cursor_while_held: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Ripple,
            highlight_primary_clicks: true,
            primary_color: [54, 169, 225, 166],
            show_primary_release_crosshairs: false,
            highlight_secondary_clicks: true,
            secondary_color: [89, 184, 106, 166],
            show_secondary_release_crosshairs: false,
            highlight_middle_clicks: true,
            middle_color: [242, 193, 78, 166],
            show_middle_release_crosshairs: false,
            // `Color.Transparent`.
            always_color: [255, 255, 255, 0],
            radius: 20,
            fade_delay: 500,
            fade_duration: 250,
            ripple_size: 60,
            ripple_intensity: 0.7,
            ripple_duration: 500,
            follow_cursor_while_held: true,
        }
    }
}

impl Options {
    /// `Validate`: keeps settings read from disk inside the window's limits.
    pub fn validate(&mut self) {
        self.radius = self.radius.clamp(5, 500);
        self.fade_delay = self.fade_delay.clamp(0, 10_000);
        self.fade_duration = self.fade_duration.clamp(0, 10_000);
        self.ripple_size = self.ripple_size.clamp(10, 300);
        self.ripple_intensity = if self.ripple_intensity.is_finite() { self.ripple_intensity.clamp(0.15, 1.35) } else { 0.7 };
        self.ripple_duration = self.ripple_duration.clamp(60, 2000);
    }

    pub fn is_button_enabled(&self, button: Button) -> bool {
        match button {
            Button::Primary => self.highlight_primary_clicks,
            Button::Secondary => self.highlight_secondary_clicks,
            Button::Middle => self.highlight_middle_clicks,
        }
    }

    pub fn color(&self, button: Button) -> [u8; 4] {
        match button {
            Button::Primary => self.primary_color,
            Button::Secondary => self.secondary_color,
            Button::Middle => self.middle_color,
        }
    }

    pub fn show_release_crosshairs(&self, button: Button) -> bool {
        match button {
            Button::Primary => self.highlight_primary_clicks && self.show_primary_release_crosshairs,
            Button::Secondary => self.highlight_secondary_clicks && self.show_secondary_release_crosshairs,
            Button::Middle => self.highlight_middle_clicks && self.show_middle_release_crosshairs,
        }
    }
}

/// A button going down or up, from the mouse hook, with its time in milliseconds on the highlighter's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonEvent {
    pub button: Button,
    pub pressed: bool,
    pub position: (i32, i32),
    pub time: f64,
}

/// `MouseHighlight`.
#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    id: u64,
    pub position: (i32, i32),
    pub button: Button,
    pub started: f64,
    pub released: Option<f64>,
    pub crosshairs: bool,
}

/// `Around`: the square of side `2 * radius + 1` centred on a pixel.
fn around(center: (i32, i32), radius: i32) -> Rect {
    Rect::new(center.0 - radius, center.1 - radius, radius * 2 + 1, radius * 2 + 1)
}

/// `SKMaskFilter.CreateBlur(SKBlurStyle.Normal, 3)` of a ripple's glow.
const GLOW_SIGMA: f32 = 3.0;

/// At most this many effects are kept (`_highlights.Count > 64`).
const MAX_HIGHLIGHTS: usize = 64;

/// `MouseHighlighterService`'s state: the effects and the buttons being held.
#[derive(Clone, Debug)]
pub struct Highlighter {
    options: Options,
    cursor: (i32, i32),
    highlights: Vec<Highlight>,
    held: [Option<u64>; 3],
    next_id: u64,
}

impl Highlighter {
    pub fn new(mut options: Options, cursor: (i32, i32)) -> Self {
        options.validate();
        Self { options, cursor, highlights: Vec::new(), held: [None; 3], next_id: 0 }
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn cursor(&self) -> (i32, i32) {
        self.cursor
    }

    pub fn highlights(&self) -> &[Highlight] {
        &self.highlights
    }

    /// `UpdateOptions`: new options clear the effects.
    pub fn update_options(&mut self, mut options: Options) {
        options.validate();
        self.options = options;
        self.highlights.clear();
        self.held = [None; 3];
    }

    /// `MoveCursor`: held circles follow the pointer, and held ripples too with Follow cursor while held.
    pub fn move_cursor(&mut self, p: (i32, i32)) {
        self.cursor = p;
        if self.options.mode != Mode::Ripple || self.options.follow_cursor_while_held {
            for id in self.held.iter().flatten() {
                if let Some(h) = self.highlights.iter_mut().find(|h| h.id == *id) {
                    h.position = p;
                }
            }
        }
    }

    fn held_mut(&mut self, button: Button) -> Option<&mut Highlight> {
        let id = self.held[button.index()]?;
        self.highlights.iter_mut().find(|h| h.id == id)
    }

    /// A button event: the pointer moves to it, then the press or release.
    pub fn input(&mut self, e: ButtonEvent) {
        self.move_cursor(e.position);
        if e.pressed { self.press(e.button, e.position, e.time) } else { self.release(e.button, e.position, e.time) }
    }

    /// `Press`.
    pub fn press(&mut self, button: Button, p: (i32, i32), time: f64) {
        if !self.options.is_button_enabled(button) {
            return;
        }
        if let Some(previous) = self.held_mut(button) {
            previous.released = Some(time);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.highlights.push(Highlight { id, position: p, button, started: time, released: None, crosshairs: false });
        self.held[button.index()] = Some(id);
    }

    /// `Release`: the held effect starts to fade, and a ripple leaves its crosshairs when they are on.
    pub fn release(&mut self, button: Button, p: (i32, i32), time: f64) {
        let Some(h) = self.held_mut(button) else { return };
        h.released = Some(time);
        self.held[button.index()] = None;
        if self.options.mode == Mode::Ripple && self.options.show_release_crosshairs(button) {
            let id = self.next_id;
            self.next_id += 1;
            self.highlights.push(Highlight { id, position: p, button, started: time, released: Some(time), crosshairs: true });
        }
    }

    /// After the hook's queue overflowed: the effects go, and the buttons still down start again (`ConsumeOverflow`).
    pub fn reset(&mut self, cursor: (i32, i32), pressed: [bool; 3], time: f64) {
        self.highlights.clear();
        self.held = [None; 3];
        self.move_cursor(cursor);
        for b in Button::ALL {
            if pressed[b.index()] {
                self.press(b, cursor, time);
            }
        }
    }

    /// `OnTick`: drops the effects that have faded, and the oldest released ones past 64.
    pub fn tick(&mut self, time: f64) {
        let life = if self.options.mode == Mode::Ripple { self.options.ripple_duration } else { self.options.fade_delay + self.options.fade_duration };
        self.highlights.retain(|h| h.released.is_none_or(|r| time - r < f64::from(life)));
        while self.highlights.len() > MAX_HIGHLIGHTS {
            match self.highlights.iter().position(|h| h.released.is_some()) {
                Some(i) => {
                    self.highlights.remove(i);
                }
                None => break,
            }
        }
    }

    /// `GetEffectBounds`: what has to be drawn on the monitor at `screen`, `None` when nothing.
    pub fn effect_bounds(&self, screen: Rect) -> Option<Rect> {
        let o = &self.options;
        let mut bounds = Rect::default();
        if o.mode == Mode::Circle && o.always_color[3] > 0 {
            bounds = around(self.cursor, o.radius + 2).intersect(&screen);
        }
        for h in &self.highlights {
            if o.color(h.button)[3] == 0 {
                continue;
            }
            let radius = if o.mode == Mode::Ripple { o.ripple_size / 2 + 12 } else { o.radius + 2 };
            let effect = around(h.position, radius).intersect(&screen);
            if !effect.is_empty() {
                bounds = if bounds.is_empty() { effect } else { bounds.union(&effect) };
            }
        }
        let bounds = bounds.intersect(&screen);
        (!bounds.is_empty()).then_some(bounds)
    }

    /// `Draw`: the effects inside `bounds` at `time`, as a premultiplied pixmap of its size.
    pub fn render(&self, bounds: Rect, time: f64) -> Option<Pixmap> {
        let mut pixmap = Pixmap::new(bounds.width.max(1) as u32, bounds.height.max(1) as u32)?;
        let o = &self.options;
        let shift = Transform::from_translate(-bounds.x as f32, -bounds.y as f32);
        let center = |p: (i32, i32)| (p.0 as f32, p.1 as f32);
        if o.mode == Mode::Circle {
            fill_circle(&mut pixmap, center(self.cursor), o.radius as f32, o.always_color, 1.0, shift);
        }
        for h in &self.highlights {
            let color = o.color(h.button);
            let c = center(h.position);
            if o.mode == Mode::Circle {
                fill_circle(&mut pixmap, c, o.radius as f32, color, fade_opacity(h, o, time), shift);
                continue;
            }
            let duration = f64::from(o.ripple_duration);
            let progress = ((time - h.started) / duration).clamp(0.0, 1.0);
            let fade = h.released.map_or(1.0, |r| 1.0 - ((time - r) / duration).clamp(0.0, 1.0));
            let radius = (f64::from(o.ripple_size) / 2.0 * (0.35 + 0.65 * progress)) as f32;
            let paint = paint(color, fade * o.ripple_intensity);
            let stroke = Stroke { width: (3.0 * o.ripple_intensity) as f32, line_cap: LineCap::Butt, ..Default::default() };
            if h.crosshairs {
                let gap = radius * 0.4;
                let mut pb = PathBuilder::new();
                for (from, to) in [
                    ((c.0 - radius, c.1), (c.0 - gap, c.1)),
                    ((c.0 + gap, c.1), (c.0 + radius, c.1)),
                    ((c.0, c.1 - radius), (c.0, c.1 - gap)),
                    ((c.0, c.1 + gap), (c.0, c.1 + radius)),
                ] {
                    pb.move_to(from.0, from.1);
                    pb.line_to(to.0, to.1);
                }
                if let (Some(path), Some(paint)) = (pb.finish(), paint) {
                    pixmap.stroke_path(&path, &paint, &stroke, shift, None);
                }
            } else {
                // The glow: the filled circle through `SKMaskFilter.CreateBlur(Normal, 3)` at 30% of the ring, blurred in
                // a layer around the circle only (its radius and the blur's reach).
                let half = radius.ceil() as i32 + blur_reach(GLOW_SIGMA) as i32 + 1;
                if let Some(mut layer) = Pixmap::new((2 * half + 1) as u32, (2 * half + 1) as u32) {
                    let (left, top) = (h.position.0 - half, h.position.1 - half);
                    let local = Transform::from_translate(-left as f32, -top as f32);
                    fill_circle(&mut layer, c, radius, color, fade * o.ripple_intensity * 0.3, local);
                    blur_pixmap(&mut layer, GLOW_SIGMA, GLOW_SIGMA);
                    pixmap.draw_pixmap(left - bounds.x, top - bounds.y, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                }
                if let (Some(path), Some(paint)) = (PathBuilder::from_circle(c.0, c.1, radius), paint) {
                    pixmap.stroke_path(&path, &paint, &stroke, shift, None);
                }
            }
        }
        Some(pixmap)
    }
}

/// `FadeOpacity`: a circle keeps its full color for the fade delay after the release, then fades out.
fn fade_opacity(h: &Highlight, o: &Options, time: f64) -> f64 {
    let Some(released) = h.released else { return 1.0 };
    let age = time - released - f64::from(o.fade_delay);
    if age < 0.0 {
        return 1.0;
    }
    if o.fade_duration == 0 { 0.0 } else { (1.0 - age / f64::from(o.fade_duration)).clamp(0.0, 1.0) }
}

/// `Paint(color, opacity)`: antialiased, the alpha scaled and rounded. `None` when nothing would show.
fn paint(c: [u8; 4], opacity: f64) -> Option<Paint<'static>> {
    let alpha = (f64::from(c[3]) * opacity).round_ties_even().clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        return None;
    }
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], alpha));
    p.anti_alias = true;
    Some(p)
}

fn fill_circle(pixmap: &mut Pixmap, c: (f32, f32), radius: f32, color: [u8; 4], opacity: f64, shift: Transform) {
    if let (Some(path), Some(paint)) = (PathBuilder::from_circle(c.0, c.1, radius), paint(color, opacity)) {
        pixmap.fill_path(&path, &paint, FillRule::Winding, shift, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle_options() -> Options {
        Options { mode: Mode::Circle, ..Default::default() }
    }

    #[test]
    fn options_are_kept_in_their_limits() {
        let mut o = Options { radius: 1, fade_delay: -5, ripple_size: 900, ripple_intensity: f64::NAN, ripple_duration: 10, ..Default::default() };
        o.validate();
        assert_eq!((o.radius, o.fade_delay, o.ripple_size, o.ripple_intensity, o.ripple_duration), (5, 0, 300, 0.7, 60));
    }

    #[test]
    fn presses_follow_the_cursor_and_fade_after_release() {
        let mut h = Highlighter::new(circle_options(), (0, 0));
        h.press(Button::Primary, (10, 10), 0.0);
        h.move_cursor((20, 30));
        assert_eq!(h.highlights()[0].position, (20, 30));
        h.release(Button::Primary, (20, 30), 100.0);
        // Released: stays for the fade delay and duration (500 + 250), then goes.
        h.tick(849.0);
        assert_eq!(h.highlights().len(), 1);
        h.tick(850.0);
        assert!(h.highlights().is_empty());
    }

    #[test]
    fn ripples_stay_where_pressed_unless_they_follow() {
        let mut o = Options { follow_cursor_while_held: false, ..Default::default() };
        let mut h = Highlighter::new(o.clone(), (0, 0));
        h.press(Button::Secondary, (5, 5), 0.0);
        h.move_cursor((50, 50));
        assert_eq!(h.highlights()[0].position, (5, 5));
        o.follow_cursor_while_held = true;
        h.update_options(o);
        assert!(h.highlights().is_empty());
    }

    #[test]
    fn release_crosshairs_and_disabled_buttons() {
        let o = Options { show_middle_release_crosshairs: true, highlight_secondary_clicks: false, ..Default::default() };
        let mut h = Highlighter::new(o, (0, 0));
        h.press(Button::Secondary, (1, 1), 0.0);
        assert!(h.highlights().is_empty());
        h.press(Button::Middle, (1, 1), 0.0);
        h.release(Button::Middle, (3, 4), 10.0);
        assert_eq!(h.highlights().len(), 2);
        assert!(h.highlights()[1].crosshairs && h.highlights()[1].position == (3, 4));
        // A second press of a held button releases the first one.
        h.press(Button::Primary, (0, 0), 20.0);
        h.press(Button::Primary, (0, 0), 30.0);
        assert_eq!(h.highlights()[2].released, Some(30.0));
    }

    #[test]
    fn at_most_64_released_effects_are_kept() {
        let mut h = Highlighter::new(Options::default(), (0, 0));
        for i in 0..80 {
            h.press(Button::Primary, (i, 0), f64::from(i));
            h.release(Button::Primary, (i, 0), f64::from(i));
        }
        h.tick(80.0);
        assert_eq!(h.highlights().len(), 64);
        assert_eq!(h.highlights()[0].position, (16, 0));
    }

    #[test]
    fn effect_bounds_cover_the_effects_on_one_monitor() {
        let screen = Rect::new(0, 0, 1920, 1080);
        let mut h = Highlighter::new(Options::default(), (100, 100));
        assert_eq!(h.effect_bounds(screen), None);
        h.press(Button::Primary, (100, 100), 0.0);
        // Ripple: half the ripple size plus 12 around the press.
        assert_eq!(h.effect_bounds(screen), Some(Rect::new(58, 58, 85, 85)));
        assert_eq!(h.effect_bounds(Rect::new(1920, 0, 1920, 1080)), None);
        // Circle mode with an always color: around the cursor even without a press.
        let h = Highlighter::new(Options { mode: Mode::Circle, always_color: [255, 0, 0, 100], ..Default::default() }, (0, 0));
        assert_eq!(h.effect_bounds(screen), Some(Rect::new(0, 0, 23, 23)));
    }

    #[test]
    fn a_circle_is_drawn_in_the_button_color() {
        let mut h = Highlighter::new(circle_options(), (50, 50));
        h.press(Button::Primary, (50, 50), 0.0);
        let bounds = h.effect_bounds(Rect::new(0, 0, 200, 200)).unwrap();
        let pixmap = h.render(bounds, 10.0).unwrap();
        let mid = pixmap.pixel((50 - bounds.x) as u32, (50 - bounds.y) as u32).unwrap().demultiply();
        // Premultiplied and back, a channel may be one off.
        let close = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(close(mid.red(), 54) && close(mid.green(), 169) && close(mid.blue(), 225) && mid.alpha() == 166, "{mid:?}");
        let corner = pixmap.pixel(0, 0).unwrap();
        assert_eq!(corner.alpha(), 0);
    }

    #[test]
    fn the_glow_is_the_same_wherever_the_effects_reach() {
        // Two ripples far apart: the first one draws the same pixels as when it is alone.
        let screen = Rect::new(0, 0, 3000, 2000);
        let mut one = Highlighter::new(Options::default(), (100, 100));
        one.press(Button::Primary, (100, 100), 0.0);
        let mut two = one.clone();
        two.press(Button::Secondary, (2500, 1500), 0.0);
        let (b1, b2) = (one.effect_bounds(screen).unwrap(), two.effect_bounds(screen).unwrap());
        let (p1, p2) = (one.render(b1, 400.0).unwrap(), two.render(b2, 400.0).unwrap());
        for (x, y) in [(100, 100), (120, 100), (130, 100), (100, 135)] {
            let a = p1.pixel((x - b1.x) as u32, (y - b1.y) as u32).unwrap();
            let b = p2.pixel((x - b2.x) as u32, (y - b2.y) as u32).unwrap();
            assert_eq!(a, b, "({x}, {y})");
        }
    }

    #[test]
    fn a_ripple_ring_grows_and_has_a_glow() {
        let mut h = Highlighter::new(Options::default(), (100, 100));
        h.press(Button::Primary, (100, 100), 0.0);
        let bounds = h.effect_bounds(Rect::new(0, 0, 400, 400)).unwrap();
        // At the end the ring's radius is 30: a pixel on it is drawn, the centre only has the faint glow.
        let pixmap = h.render(bounds, 500.0).unwrap();
        let on_ring = pixmap.pixel((130 - bounds.x) as u32, (100 - bounds.y) as u32).unwrap().alpha();
        let centre = pixmap.pixel((100 - bounds.x) as u32, (100 - bounds.y) as u32).unwrap().alpha();
        assert!(on_ring > 60, "{on_ring}");
        assert!(centre > 0 && centre < 40, "{centre}");
    }
}
