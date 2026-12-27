//! Wrapped text with its lines a fractional line height apart, as Avalonia's `TextLayout` places them.
//!
//! GPUI's `StyledText` rounds the line height to whole device pixels (`Window::pixel_snap`). Avalonia does not: a
//! `TextBlock` without a `LineHeight` puts line n at n × the font's line height and its glyphs on the nearest device
//! pixel, and only the block's height is rounded up (layout rounding). For Segoe UI 14px (1.33: 18.62px) that is
//! 19, 18, 19, 19, 18... device pixels a line at 100%, where `StyledText` gives 19 every line, so a long message drifts
//! a line in 30 (#1080). [`LineText`] lays out the same shaped lines as `StyledText` and paints them at the unrounded
//! line height, or at `StyledText`'s rounded one when asked to.
//!
//! A paragraph with right-to-left text breaks in logical order ([`crate::bidi::break_lines`], #1291), where GPUI would
//! break it by where the glyphs sit from the left; [`wrapping`] gives such text a [`LineText`] and leaves other text to
//! GPUI's own `StyledText`.

use crate::layout_round;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, HighlightStyle, InspectorElementId, IntoElement as _,
    LayoutId, Pixels, SharedString, Size, Style, TextRun, TextStyle, WhiteSpace, Window, WrappedLine, px,
};
use std::{cell::RefCell, ops::Range, rc::Rc};

/// `text` as a wrapped label: a [`LineText`] (lines the rounded line height apart, as `StyledText` places them) when it
/// has right-to-left text, so its lines break in reading order (#1291); otherwise GPUI's `StyledText`, unchanged.
pub fn wrapping(text: impl Into<SharedString>) -> AnyElement {
    let text: SharedString = text.into();
    if crate::bidi::has_right_to_left(&text) { LineText::new(text).into_any_element() } else { text.into_any_element() }
}

/// The height of `rows` lines `line_height` apart at `scale`: up to whole device pixels, as Avalonia rounds a
/// `TextBlock`'s desired size.
pub fn block_height(rows: usize, line_height: f32, scale: f32) -> f32 {
    layout_round::round_up(rows as f32 * line_height, scale)
}

/// The top of row `row` from the top of the text: `row` × the unrounded line height.
pub fn row_top(row: usize, line_height: f32) -> f32 {
    row as f32 * line_height
}

/// The shaped lines of a [`LineText`], kept for hit testing and selection after layout.
#[derive(Clone, Default)]
pub struct LineTextLayout(Rc<RefCell<Option<Placed>>>);

struct Placed {
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
}

/// One shaping of the text for a width, from a layout measure.
struct Measured {
    /// The width it was wrapped at, if any.
    wrap_width: Option<Pixels>,
    /// Its widest line, before `StyledText`'s rounding up of the measured width.
    widest: Pixels,
    lines: Vec<WrappedLine>,
}

/// Which of a text's measurements (each its wrap width, if any, and its widest line) to paint in bounds `width` wide:
/// the latest wrapped at that width, within `slack` (GPUI rounds the bounds to device pixels); else the latest whose
/// lines all fit and that was wrapped no narrower, which wrapping again at `width` would give line for line. A
/// narrower sizing probe might break lines that fit the bounds, so it is never taken. `None`: shape again.
pub fn pick_measurement(measured: &[(Option<f32>, f32)], width: f32, slack: f32) -> Option<usize> {
    measured
        .iter()
        .rposition(|&(wrap, _)| wrap.is_some_and(|w| (w - width).abs() <= slack))
        .or_else(|| measured.iter().rposition(|&(wrap, widest)| widest <= width + slack && wrap.is_none_or(|w| w >= width - slack)))
}

impl LineTextLayout {
    /// The text's bounds, its line height and lines, once it has been laid out.
    pub fn with<R>(&self, f: impl FnOnce(Bounds<Pixels>, Pixels, &[WrappedLine]) -> R) -> Option<R> {
        self.0.borrow().as_ref().map(|p| f(p.bounds, p.line_height, &p.lines))
    }
}

/// Text drawn as `StyledText` draws it, its lines the inherited line height apart: unrounded with
/// [`LineText::exact`], rounded to device pixels as `StyledText` rounds it otherwise. It does not truncate
/// (`text_overflow`) or clamp lines (`line_clamp`), which no caller asks of it.
pub struct LineText {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    exact: bool,
    layout: LineTextLayout,
    measured: Rc<RefCell<Vec<Measured>>>,
}

impl LineText {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), highlights: Vec::new(), exact: false, layout: LineTextLayout::default(), measured: Rc::default() }
    }

    /// Lines `line height` apart without rounding it, as Avalonia's `TextLayout`; the height is rounded up to whole
    /// device pixels.
    pub fn exact(mut self, exact: bool) -> Self {
        self.exact = exact;
        self
    }

    /// Styles over byte ranges of the text, in order and not overlapping.
    pub fn with_highlights(mut self, highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>) -> Self {
        self.highlights = highlights.into_iter().collect();
        self
    }

    /// The layout, filled in when the text is laid out.
    pub fn layout(&self) -> &LineTextLayout {
        &self.layout
    }
}

/// `StyledText::compute_runs`: the default style with the highlights over it.
fn runs(text: &str, style: &TextStyle, highlights: &[(Range<usize>, HighlightStyle)]) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut ix = 0;
    for (range, highlight) in highlights {
        if ix < range.start {
            runs.push(style.to_run(range.start - ix));
        }
        runs.push(style.clone().highlight(*highlight).to_run(range.len()));
        ix = range.end;
    }
    if ix < text.len() {
        runs.push(style.to_run(text.len() - ix));
    }
    runs
}

/// `runs` cut to the bytes `range`.
fn clip_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut clipped = Vec::new();
    let mut start = 0;
    for run in runs {
        let end = start + run.len;
        let (from, to) = (start.max(range.start), end.min(range.end));
        if from < to {
            clipped.push(TextRun { len: to - from, ..run.clone() });
        }
        start = end;
    }
    clipped
}

/// `text` shaped into lines, wrapped at `wrap_width` if any: right-to-left paragraphs broken in logical order first
/// ([`crate::bidi::break_lines`]), each of their lines then laid out alone.
fn shape(text: &SharedString, font_size: Pixels, runs: &[TextRun], wrap_width: Option<Pixels>, window: &Window) -> Vec<WrappedLine> {
    let system = window.text_system();
    let text = match wrap_width {
        Some(width) => crate::bidi::break_lines(text, f32::from(width), |range| {
            let runs = clip_runs(runs, range.clone());
            f32::from(system.layout_line(&text[range], font_size, &runs, None).width)
        })
        .map_or_else(|| text.clone(), SharedString::from),
        None => text.clone(),
    };
    system.shape_text(text, font_size, runs, wrap_width, None).map(|l| l.into_vec()).unwrap_or_default()
}

impl Element for LineText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let unrounded = style.line_height.to_pixels(font_size.into(), rem);
        let line_height = if self.exact { unrounded } else { window.pixel_snap(unrounded) };
        let scale = window.scale_factor();
        let wraps = style.white_space == WhiteSpace::Normal;
        let runs = runs(&self.text, &style, &self.highlights);
        let (text, exact, measured) = (self.text.clone(), self.exact, self.measured.clone());
        measured.borrow_mut().clear();
        // GPUI Fast keeps the size it had measured, in device pixels, while the measured one stays the same in logical
        // pixels: also when the window's scale changed, as on another monitor. A style that differs at each scale has it
        // measured again. Only an element that scrolls uses this width.
        let style = Style { scrollbar_width: px(1000.0).into(), ..Style::default() };
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let wrap_width = if wraps {
                known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(x) => Some(x),
                    _ => None,
                })
            } else {
                None
            };
            let lines = shape(&text, font_size, &runs, wrap_width, window);
            // As `StyledText` measures: the widest line, then up to a whole pixel.
            let mut size = Size::<Pixels>::default();
            let mut widest = px(0.0);
            let mut rows = 0;
            for line in &lines {
                let line_size = line.size(line_height);
                rows += line.wrap_boundaries().len() + 1;
                widest = widest.max(line_size.width);
                size.width = size.width.max(line_size.width).ceil();
            }
            size.height = if exact { px(block_height(rows, f32::from(line_height), scale)) } else { line_height * rows as f32 };
            measured.borrow_mut().push(Measured { wrap_width, widest, lines });
            size
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let unrounded = style.line_height.to_pixels(font_size.into(), rem);
        let line_height = if self.exact { unrounded } else { window.pixel_snap(unrounded) };
        // Taffy measures a text several times (sizing probes) and may take the final size from its cache, so the last
        // measurement is not always the one laid out ([`pick_measurement`]).
        let slack = 0.5 / window.scale_factor() + 0.01;
        let mut measured = std::mem::take(&mut *self.measured.borrow_mut());
        let keys: Vec<(Option<f32>, f32)> = measured.iter().map(|m| (m.wrap_width.map(f32::from), f32::from(m.widest))).collect();
        let lines = match pick_measurement(&keys, f32::from(bounds.size.width), slack) {
            Some(i) => measured.swap_remove(i).lines,
            None => {
                let wraps = style.white_space == WhiteSpace::Normal;
                let runs = runs(&self.text, &style, &self.highlights);
                let wrap_width = wraps.then_some(bounds.size.width);
                shape(&self.text, font_size, &runs, wrap_width, window)
            }
        };
        *self.layout.0.borrow_mut() = Some(Placed { lines, line_height, bounds });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let placed = self.layout.0.borrow();
        let Some(placed) = placed.as_ref() else { return };
        let align = window.text_style().text_align;
        let mut origin = placed.bounds.origin;
        for line in &placed.lines {
            let _ = line.paint_background(origin, placed.line_height, align, Some(placed.bounds), window, cx);
            let _ = line.paint(origin, placed.line_height, align, Some(placed.bounds), window, cx);
            origin.y += line.size(placed.line_height).height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{block_height, clip_runs, pick_measurement, row_top};
    use gpui::px;

    /// Segoe UI's line height: (2210 + 514) / 2048 of the font size.
    const SEGOE: f32 = 2724.0 / 2048.0;

    #[test]
    fn rows_are_the_unrounded_line_height_apart() {
        // 14px Segoe UI: 18.62px a line. The baselines C# draws at 100% (rows 0 to 3 of a message box, measured on
        // Tesseract) are 19, 18 and 19 pixels apart: round(n × 18.62).
        let lh = 14.0 * SEGOE;
        let tops: Vec<f32> = (0..4).map(|r| row_top(r, lh).round()).collect();
        assert_eq!(tops, [0.0, 19.0, 37.0, 56.0]);
        // At 150% (27.93 device pixels a line), rows 0, 1, 2 and 3 and 20: 27.93 × 20 = 558.6, where 28 a line would
        // be 560.
        let tops: Vec<f32> = [0, 1, 2, 3, 20].into_iter().map(|r| (row_top(r, lh) * 1.5).round()).collect();
        assert_eq!(tops, [0.0, 28.0, 56.0, 84.0, 559.0]);
    }

    #[test]
    fn the_block_is_rounded_up_once() {
        let lh = 14.0 * SEGOE;
        // One line: 18.62 up to 19; three: 55.86 up to 56 (19 a line would be 57).
        assert_eq!(block_height(1, lh, 1.0), 19.0);
        assert_eq!(block_height(3, lh, 1.0), 56.0);
        // At 125%: three lines are 69.83 device pixels, up to 70.
        assert_eq!(block_height(3, lh, 1.25) * 1.25, 70.0);
        // A whole line height stays as it is.
        assert_eq!(block_height(4, 18.0, 1.0), 72.0);
    }

    #[test]
    fn the_measurement_wrapped_at_the_bounds_width_is_painted() {
        // A message box column at 125%: 464 device pixels, 371.2 logical. Taffy probed at 300 and with no width, then
        // laid it out at 371.2; the measured width was rounded up to 372, past the bounds, which must not matter.
        let slack = 0.5 / 1.25 + 0.01;
        let m = [(Some(371.2), 371.1), (Some(300.0), 299.0), (None, 900.0)];
        assert_eq!(pick_measurement(&m, 371.2, slack), Some(0));
        // GPUI rounded the bounds to 371.0 (463.75 device pixels down): still the same measurement.
        assert_eq!(pick_measurement(&m, 371.0, slack), Some(0));
        // Shrink to fit: wrapped at 500, every line fits the 420 wide bounds it got.
        assert_eq!(pick_measurement(&[(Some(500.0), 419.6), (Some(300.0), 290.0)], 420.0, slack), Some(0));
        // A narrower probe whose lines fit is never taken: it may break lines the bounds have room for.
        assert_eq!(pick_measurement(&[(Some(300.0), 290.0)], 420.0, slack), None);
        // Text that doesn't wrap: its one measurement.
        assert_eq!(pick_measurement(&[(None, 120.0)], 121.0, slack), Some(0));
    }

    /// A window moved to a monitor with another scale lays its text out for that scale, on the frames after the first one
    /// there too.
    #[gpui::test]
    fn another_scale_measures_the_text_again(cx: &mut gpui::TestAppContext) {
        use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, VisualTestContext, div, size};
        struct Row;
        impl gpui::Render for Row {
            fn render(&mut self, window: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
                crate::border::set_scale(window);
                let text = div().flex_1().child(super::LineText::new("a text that takes most of the width").into_any_element());
                div().w(px(400.0)).flex().child(text).child(div().debug_selector(|| "button".into()).w(px(50.0)).h(px(10.0)))
            }
        }
        cx.update(gpui::init);
        let window = cx.add_window(|_, _| Row);
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        for scale in [2.0, 1.0, 1.5, 1.0] {
            cx.simulate_scale_factor_change(scale);
            cx.simulate_resize(size(px(500.0), px(300.0)));
            for frame in 0..3 {
                window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.run_until_parked();
                let right = cx.debug_bounds("button").unwrap().right();
                assert_eq!(right, px(400.0), "at {scale}, frame {frame}");
            }
        }
    }

    #[test]
    fn runs_are_cut_to_a_range() {
        let run = |len| gpui::TextRun { len, font: gpui::font("Inter"), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let runs = [run(3), run(4), run(5)];
        let lens = |range| clip_runs(&runs, range).iter().map(|r| r.len).collect::<Vec<_>>();
        assert_eq!(lens(0..12), [3, 4, 5]);
        assert_eq!(lens(2..8), [1, 4, 1]);
        assert_eq!(lens(3..7), [4]);
        assert_eq!(lens(5..5), Vec::<usize>::new());
    }
}
