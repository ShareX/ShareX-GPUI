//! The adjustment editors (#122 part 8a, `Dialogs/AdjustmentEditor.cs`) and Image > Adjustments' dialogs
//! (`AdjustmentDialogAsync`, with a live preview): one form per adjustment kind, used by the dialog and by the
//! Properties panel for an adjustment layer. Levels, Curves and Color Lookup came with part 8b; Match Color, Replace
//! Color and HDR Toning, with editors of their own, come with part 8c.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, SharedString, Window, WindowHandle, div, px};
use sharex_l10n::{Key, photo_editor as s, tr};
use sharex_photo_editor::adjustment::{AdjustmentKind, AdjustmentSettings};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor::imaging::{adjustments, color_match};
use sharex_photo_editor::layer::{LayerContent, LayerId};
use sharex_photo_editor::resources::{FOREGROUND_TO_BACKGROUND, GradientDefinition};
use sharex_ui::hsla;

use crate::form::FormView;
use crate::window::PhotoEditorWindow;

/// The LUT picker's types (`ColorLookupEditor`): LUT files (`*.cube`, `*.3dl`), then every file.
fn lut_types() -> Vec<sharex_ui::save_dialog::FileType> {
    sharex_ui::open_dialog::type_and_all(tr(s::ColorLookupEditor_LutFiles), &["cube", "3dl"])
}

/// What a change in the editor runs (`changed`).
pub(crate) type Changed = Rc<dyn Fn(&mut App)>;

/// The kinds whose editor is ported.
pub(crate) const PORTED_KINDS: [AdjustmentKind; 20] = [
    AdjustmentKind::ReplaceColor,
    AdjustmentKind::MatchColor,
    AdjustmentKind::HdrToning,
    AdjustmentKind::Levels,
    AdjustmentKind::Curves,
    AdjustmentKind::ColorLookup,
    AdjustmentKind::BrightnessContrast,
    AdjustmentKind::Exposure,
    AdjustmentKind::Vibrance,
    AdjustmentKind::HueSaturation,
    AdjustmentKind::ColorBalance,
    AdjustmentKind::BlackAndWhite,
    AdjustmentKind::PhotoFilter,
    AdjustmentKind::ChannelMixer,
    AdjustmentKind::Posterize,
    AdjustmentKind::Threshold,
    AdjustmentKind::GradientMap,
    AdjustmentKind::SelectiveColor,
    AdjustmentKind::Invert,
    AdjustmentKind::Desaturate,
];

/// The kind of an Image > Adjustments command with a dialog this part has (`image.adjust.<Kind>`, not Invert or
/// Desaturate, which apply at once).
pub(crate) fn dialog_kind(id: &str) -> Option<AdjustmentKind> {
    let kind = AdjustmentKind::from_id(id.strip_prefix("image.adjust.")?)?;
    (PORTED_KINDS.contains(&kind) && !matches!(kind, AdjustmentKind::Invert | AdjustmentKind::Desaturate)).then_some(kind)
}

/// The window the editor's colour pickers and gradient editor answer to, and the colours a new gradient starts from.
#[derive(Clone)]
pub(crate) struct Host {
    pub editor: WindowHandle<PhotoEditorWindow>,
    pub foreground: Color,
    pub background: Color,
    /// The image the editor shows the histogram of and Levels' Auto reads (`histogramSource`).
    pub source: Option<Rc<tiny_skia::Pixmap>>,
    /// What Match Color reads of the editor, for that kind only.
    pub match_color: Option<Rc<MatchContext>>,
    /// The editor is the Properties panel's, whose `Composite` C# repaints in place: Replace Color samples the image
    /// as shown at the press, not `source`.
    pub live: bool,
}

/// What Match Color's editor reads of the editor (`IEditorHost`): the target document, its active layer and selection,
/// and the open documents a source can come from.
pub(crate) struct MatchContext {
    pub target_doc: u64,
    /// The active layer when the editor was made: the adjustment layer itself in the Properties panel.
    pub target_layer: Option<LayerId>,
    /// `"{DisplayName} ({ActiveLayer.Name}, RGB/8)"`.
    pub label: String,
    /// Whether the target has a selection (Use Selection in Target is enabled); the selection itself is read when
    /// measured, as `SelectionAt` reads it.
    pub target_has_selection: bool,
    /// The target is the document as shown now (the Properties panel's editor, whose `Composite` C# repaints in place),
    /// not the image the dialog was opened on.
    pub live_target: bool,
    /// `editor.Views`, in tab order.
    pub docs: Vec<MatchDoc>,
}

/// An open document as a Match Color source: its name, whether it has a selection, and its layers for the Layer combo.
pub(crate) struct MatchDoc {
    pub id: u64,
    pub name: SharedString,
    pub has_selection: bool,
    /// Top-down, without groups, adjustment layers and the target layer (which changes under the live preview).
    pub layers: Vec<(LayerId, SharedString)>,
}

impl PhotoEditorWindow {
    /// Match Color's context from the active document, `None` with no document; `live_target` for the Properties
    /// panel's editor.
    pub(crate) fn match_context(&self, live_target: bool) -> Option<Rc<MatchContext>> {
        let entry = &self.docs[self.active?];
        let doc = &entry.doc;
        let target_layer = doc.active().map(|l| l.id());
        let label = format!("{} ({}, RGB/8)", doc.display_name(), doc.active().map_or("", |l| l.name.as_str()));
        let docs = self
            .docs
            .iter()
            .map(|e| MatchDoc {
                id: e.id,
                name: e.doc.display_name().into(),
                has_selection: e.doc.has_selection(),
                layers: e
                    .doc
                    .all_layers()
                    .into_iter()
                    .filter(|l| !l.is_group() && !matches!(l.content, LayerContent::Adjustment(_)) && !(e.id == entry.id && Some(l.id()) == target_layer))
                    .rev()
                    .map(|l| (l.id(), l.name.clone().into()))
                    .collect(),
            })
            .collect();
        Some(Rc::new(MatchContext { target_doc: entry.id, target_layer, label, target_has_selection: doc.has_selection(), live_target, docs }))
    }
}

/// `MatchColorEditor.MeasureTarget`: the target's statistics into the settings, over the document's selection when
/// `use_selection` and the image is the document's size (`doc_size`).
fn measure_target(settings: &mut AdjustmentSettings, target: Option<&tiny_skia::Pixmap>, selection: Option<&sharex_photo_editor::surface::Mask>, doc_size: (i32, i32), use_selection: bool) {
    let Some(target) = target else { return };
    let mask = selection.filter(|_| use_selection && (target.width() as i32, target.height() as i32) == doc_size);
    let weight = |x: i32, y: i32| mask.map_or(1.0, |m| m.get(x, y) as f32 / 255.0);
    if let Some(statistics) = color_match::measure(target, mask.map(|_| &weight as adjustments::Weight)) {
        color_match::store(settings, "target", statistics);
    }
}

/// `MatchColorEditor.MeasureSource`'s work: the source document flattened, or one of its layers, measured (over its
/// selection when `use_selection`), and its thumbnail at most 128 on a side.
fn measure_source(doc: &sharex_photo_editor::document::PhotoDocument, layer: Option<LayerId>, use_selection: bool) -> (Option<color_match::Statistics>, tiny_skia::Pixmap) {
    let bitmap = match layer.and_then(|id| doc.find_layer(id)) {
        Some(layer) => sharex_photo_editor::compositor::render_layer(doc, layer, true),
        None => sharex_photo_editor::compositor::flatten(doc),
    };
    let mask = doc.selection().filter(|_| use_selection);
    let weight = |x: i32, y: i32| mask.map_or(1.0, |m| m.get(x, y) as f32 / 255.0);
    let statistics = color_match::measure(&bitmap, mask.map(|_| &weight as adjustments::Weight));
    let (w, h) = thumbnail_size(bitmap.width() as i32, bitmap.height() as i32);
    (statistics, sharex_photo_editor::transforms::resize_image_pixels(&bitmap, w, h, sharex_photo_editor::resample::ResampleMethod::Bilinear))
}

/// The source preview's size: scaled to at most 128 on a side, never up, at least 1 (`(int)(width * scale)`).
fn thumbnail_size(width: i32, height: i32) -> (i32, i32) {
    let scale = (128.0 / width.max(height) as f32).min(1.0);
    (((width as f32 * scale) as i32).max(1), ((height as f32 * scale) as i32).max(1))
}

/// The room a kind's editor leaves under itself: C#'s `Build` adds its own empty form after an editor of its own
/// (Levels, Curves, ...), which the stack's spacing of 8 puts under it.
pub(crate) fn trailing_gap(kind: AdjustmentKind) -> f32 {
    if matches!(kind, AdjustmentKind::Levels | AdjustmentKind::Curves | AdjustmentKind::ColorLookup | AdjustmentKind::ReplaceColor | AdjustmentKind::MatchColor | AdjustmentKind::HdrToning) {
        8.0
    } else {
        0.0
    }
}

/// `CurveControl`'s points of `channel`, made the identity when they are missing (as its constructor does).
fn curve_points(settings: &mut AdjustmentSettings, channel: usize) -> &mut Vec<sharex_photo_editor::geometry::Point> {
    use sharex_photo_editor::geometry::Point;
    let curve = &mut settings.curves[channel];
    if curve.as_ref().is_none_or(|c| c.len() < 2) {
        *curve = Some(vec![Point::new(0.0, 0.0), Point::new(255.0, 255.0)]);
    }
    curve.as_mut().expect("set above")
}

/// `CurveControl`: the curve of `channel` over the histogram in a 256 × 256 box; a press on a point drags it, a press
/// elsewhere adds one, and a middle point dragged 20 out of the box goes.
/// A dragged point's x between its neighbours (`Math.Clamp(c.X, minX, maxX)`). C# throws when the neighbours are less
/// than 2 apart (`minX > maxX`); here the upper bound wins (D089).
pub(crate) fn drag_x(x: f32, min_x: f32, max_x: f32) -> f32 {
    x.max(min_x).min(max_x)
}

/// `CurveControl`'s own state, kept between frames: where its plot was drawn and the point being dragged.
#[derive(Clone, Default)]
struct CurveState {
    bounds: Rc<Cell<gpui::Bounds<gpui::Pixels>>>,
    drag: Rc<Cell<Option<usize>>>,
}

fn curve_control(settings: Rc<RefCell<AdjustmentSettings>>, channel: Rc<Cell<usize>>, histogram: [i32; 256], changed: Changed, state: CurveState) -> AnyElement {
    use sharex_photo_editor::geometry::Point;
    let CurveState { bounds, drag } = state;
    let to_curve = |b: gpui::Bounds<gpui::Pixels>, p: gpui::Point<gpui::Pixels>| {
        let (x, y) = (f32::from(p.x - b.origin.x), f32::from(p.y - b.origin.y));
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        Point::new((x / w * 255.0).clamp(0.0, 255.0), ((h - y) / h * 255.0).clamp(0.0, 255.0))
    };
    let to_screen = |b: gpui::Bounds<gpui::Pixels>, p: Point| {
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        gpui::point(b.origin.x + px(p.x / 255.0 * w), b.origin.y + px(h - p.y / 255.0 * h))
    };
    let paint = {
        let (settings, channel, bounds, drag, changed) = (settings.clone(), channel.clone(), bounds.clone(), drag.clone(), changed.clone());
        move |outer: gpui::Bounds<gpui::Pixels>, window: &mut Window, _: &mut App| {
            // The canvas reaches 4 past the box on every side, so the points' squares show whole at its edges; the box's
            // 1 px gray border is drawn here, under them, as the control draws over its `Border`.
            // The border is rounded on its own, as a Border's thickness is: 2 device pixels at 150%.
            let border = px(sharex_ui::border::width_at(1.0, window.scale_factor()));
            let frame = gpui::Bounds::new(gpui::point(outer.origin.x + px(4.0), outer.origin.y + px(4.0)), gpui::size(outer.size.width - px(8.0), outer.size.height - px(8.0)));
            window.paint_quad(gpui::quad(frame, px(0.0), gpui::transparent_black(), border, hsla(sharex_theme::Rgba8::rgb(0x808080)), gpui::BorderStyle::Solid));
            let b = gpui::Bounds::new(gpui::point(frame.origin.x + border, frame.origin.y + border), gpui::size(frame.size.width - border * 2.0, frame.size.height - border * 2.0));
            bounds.set(b);
            window.paint_quad(gpui::fill(b, hsla(sharex_theme::Rgba8::rgb(0x1E1E1E))));
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            // The bars `Bounds.Width / 256 + 0.5` wide, in 80-alpha grey.
            paint_histogram(&histogram, b, |bar| bar + 0.5, sharex_theme::Rgba8 { r: 200, g: 200, b: 200, a: 80 }, window);
            // The grid: quarters across and down, and the diagonal. Each quarter line is a 1px pen, antialiased as Skia
            // draws it: every device pixel it touches gets the share of the pen over it (two at 0.5 at 100%, two at
            // 0.75 at 150%), painted as device-pixel quads so GPUI's snapping doesn't widen it.
            let grid = hsla(sharex_theme::Rgba8 { r: 255, g: 255, b: 255, a: 60 });
            let scale = window.scale_factor();
            let device = |v: gpui::Pixels| (f32::from(v) * scale).round();
            let (left, top) = (device(b.origin.x), device(b.origin.y));
            let (right, bottom) = (device(b.origin.x + b.size.width), device(b.origin.y + b.size.height));
            let shade = |coverage: f32| {
                let mut c = grid;
                c.a *= coverage;
                c
            };
            for i in 1..4 {
                let quarter = i as f32 / 4.0;
                for (col, coverage) in pen_coverage(left + w * scale * quarter, scale) {
                    let bounds = gpui::Bounds::from_corners(gpui::point(px(col as f32 / scale), px(top / scale)), gpui::point(px((col + 1) as f32 / scale), px(bottom / scale)));
                    window.paint_quad(gpui::fill(bounds, shade(coverage)));
                }
                for (row, coverage) in pen_coverage(top + h * scale * quarter, scale) {
                    let bounds = gpui::Bounds::from_corners(gpui::point(px(left / scale), px(row as f32 / scale)), gpui::point(px(right / scale), px((row + 1) as f32 / scale)));
                    window.paint_quad(gpui::fill(bounds, shade(coverage)));
                }
            }
            let mut diagonal = gpui::PathBuilder::stroke(px(1.0));
            diagonal.move_to(gpui::point(b.origin.x, b.origin.y + b.size.height));
            diagonal.line_to(gpui::point(b.origin.x + b.size.width, b.origin.y));
            if let Ok(path) = diagonal.build() {
                window.paint_path(path, grid);
            }
            let mut s = settings.borrow_mut();
            let ch = channel.get();
            let points = curve_points(&mut s, ch).clone();
            let lut = adjustments::curve_lut(Some(&points));
            let color = match ch {
                1 => sharex_theme::Rgba8::rgb(0xFF0000),
                2 => sharex_theme::Rgba8::rgb(0x32CD32),
                3 => sharex_theme::Rgba8::rgb(0x1E90FF),
                _ => sharex_theme::Rgba8::rgb(0xFFFFFF),
            };
            let mut curve = gpui::PathBuilder::stroke(px(1.5));
            curve.move_to(to_screen(b, Point::new(0.0, lut[0] * 255.0)));
            for (x, v) in lut.iter().enumerate().skip(1) {
                curve.line_to(to_screen(b, Point::new(x as f32, v * 255.0)));
            }
            if let Ok(path) = curve.build() {
                window.paint_path(path, hsla(color));
            }
            for p in &points {
                let c = to_screen(b, *p);
                // An 8 × 8 rectangle with a 1 px pen on its edge: 9 × 9 to the pen's outer edge.
                let square = gpui::Bounds::new(gpui::point(c.x - px(4.5), c.y - px(4.5)), gpui::size(px(9.0), px(9.0)));
                window.paint_quad(gpui::quad(square, px(0.0), hsla(sharex_theme::Rgba8::rgb(0xFFFFFF)), px(1.0), hsla(sharex_theme::Rgba8::rgb(0x000000)), gpui::BorderStyle::Solid));
            }
            // While a point is dragged the window's moves and its release are the control's (`Pointer.Capture`).
            if drag.get().is_some() {
                let (settings, channel, drag, changed) = (settings.clone(), channel.clone(), drag.clone(), changed.clone());
                let released = drag.clone();
                window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, _| {
                    if phase == gpui::DispatchPhase::Capture {
                        released.set(None);
                    }
                });
                window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let Some(index) = drag.get() else { return };
                    // The pointer is the control's while a button is held (`Pointer.Capture`), whichever it is.
                    if e.pressed_button.is_none() {
                        drag.set(None);
                        return;
                    }
                    let (x, y) = (f32::from(e.position.x - b.origin.x), f32::from(e.position.y - b.origin.y));
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    let outside = x < -20.0 || y < -20.0 || x > w + 20.0 || y > h + 20.0;
                    {
                        let mut s = settings.borrow_mut();
                        let points = curve_points(&mut s, channel.get());
                        if index >= points.len() {
                            drag.set(None);
                            return;
                        }
                        if outside && points.len() > 2 && index > 0 && index < points.len() - 1 {
                            points.remove(index);
                            drag.set(None);
                        } else {
                            let c = to_curve(b, e.position);
                            let min_x = if index > 0 { points[index - 1].x + 1.0 } else { 0.0 };
                            let max_x = if index < points.len() - 1 { points[index + 1].x - 1.0 } else { 255.0 };
                            points[index] = Point::new(drag_x(c.x, min_x, max_x), c.y);
                        }
                    }
                    window.refresh();
                    changed(cx);
                });
            }
        }
    };
    let (for_press, for_bounds, for_drag, for_changed) = (settings, bounds, drag, changed.clone());
    let press = move |e: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
        let b = for_bounds.get();
        // The control is the plot; its border is the `Border` around it, which takes no press.
        if !b.contains(&e.position) {
            return;
        }
        let mut s = for_press.borrow_mut();
        let points = curve_points(&mut s, channel.get());
        let screen = |p: Point| to_screen(b, p);
        let hit = points.iter().position(|p| {
            let c = screen(*p);
            (f32::from(c.x - e.position.x)).abs() < 7.0 && (f32::from(c.y - e.position.y)).abs() < 7.0
        });
        let index = match hit {
            Some(i) => i,
            None => {
                let added = to_curve(b, e.position);
                points.push(added);
                points.sort_by(|a, b| a.x.total_cmp(&b.x));
                let i = points.iter().position(|p| *p == added).unwrap_or(0);
                drop(s);
                for_changed(cx);
                i
            }
        };
        for_drag.set(Some(index));
        window.refresh();
    };
    // The 256px plot in its 1px `Border`, each rounded on its own: 322 device pixels at 125%, 388 at 150%.
    let scale = sharex_ui::border::scale();
    let side = sharex_ui::layout_round::round_up(256.0, scale) + 2.0 * sharex_ui::border::width_at(1.0, scale);
    div()
        .id("pe-adjust-curve")
        .flex_none()
        .w(px(side))
        .h(px(side))
        .cursor_crosshair()
        .relative()
        .child(gpui::canvas(|_, _, _| (), move |b, _, window, cx| paint(b, window, cx)).absolute().top(px(-4.0)).left(px(-4.0)).w(px(side + 8.0)).h(px(side + 8.0)))
        // `OnPointerPressed` takes any button.
        .on_any_mouse_down(press)
        .into_any_element()
}

/// `HistogramControl`: the 256 levels as bars, scaled to the third-highest count.
fn histogram(values: [i32; 256], height: f32) -> AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(gpui::fill(bounds, hsla(sharex_theme::Rgba8::rgb(0x202020))));
            // The bars `Max(1, Bounds.Width / 256)` wide.
            paint_histogram(&values, bounds, |bar| bar.max(1.0), sharex_theme::Rgba8::rgb(0xB0B0B0), window);
        },
    )
    .w_full()
    .min_w(px(256.0))
    .h(crate::controls::up(height))
    .into_any_element()
}

/// A device-pixel column of a histogram bar: rows `from..to` above the box's bottom (whole device pixels), covered
/// `alpha` of the way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HistogramCell {
    x: i32,
    from: f32,
    to: f32,
    alpha: f32,
}

/// The device pixels (columns or rows) a 1px pen centred on `center` (device px) covers at `scale`, with the share of
/// each it covers: Skia antialiases the pen, `scale` device px wide, over every pixel it touches.
fn pen_coverage(center: f32, scale: f32) -> Vec<(i32, f32)> {
    let (from, to) = (center - scale / 2.0, center + scale / 2.0);
    let mut out = Vec::new();
    let mut pixel = from.floor();
    while pixel < to {
        let covered = to.min(pixel + 1.0) - from.max(pixel);
        if covered > 1e-3 {
            out.push((pixel as i32, covered));
        }
        pixel += 1.0;
    }
    out
}

/// A histogram's bars in `bounds`, as [`histogram_cells`] works them out, in `color`.
fn paint_histogram(values: &[i32; 256], bounds: gpui::Bounds<gpui::Pixels>, bar_width: impl Fn(f32) -> f32, color: sharex_theme::Rgba8, window: &mut Window) {
    let scale = window.scale_factor();
    let left = f32::from(bounds.origin.x) * scale;
    // Rows count up from a whole device pixel, as the columns are whole device pixels, and a full bar reaches the
    // box's top device pixel, not past it.
    let bottom = (f32::from(bounds.origin.y + bounds.size.height) * scale).round();
    let height = bottom - (f32::from(bounds.origin.y) * scale).round();
    // The bar's width is worked out in logical pixels, as C# works it out (`Bounds.Width / 256 + 0.5`), then scaled.
    let bar = bar_width(f32::from(bounds.size.width) / 256.0) * scale;
    let cells = histogram_cells(values, f32::from(bounds.size.width) * scale, height, left, bar);
    for cell in cells {
        let origin = gpui::point(px(cell.x as f32 / scale), px((bottom - cell.to) / scale));
        let size = gpui::size(px(1.0 / scale), px((cell.to - cell.from) / scale));
        let alpha = (f32::from(color.a) * cell.alpha).round() as u8;
        window.paint_quad(gpui::fill(gpui::Bounds::new(origin, size), hsla(color.with_alpha(alpha))));
    }
}

/// The bars of `HistogramControl.Render` and `CurveControl.Render` in device pixels: bar `i` is `bar_width` wide from
/// `i * width / 256`, as tall as its count over the third-highest (at most the box), and drawn antialiased as Skia
/// fills a rectangle: a column the bar only partly covers, and the row its top ends in, take the covered fraction as
/// alpha, and the pixel where both meet the smaller of the two (measured on the C# Levels dialog at 100%). The bars are drawn in order over each other (Levels' are 1.75 px wide at 100%, Curves' 1.5, so neighbours
/// share a column). GPUI would snap a fractional quad to whole pixels instead.
fn histogram_cells(values: &[i32; 256], width: f32, height: f32, left: f32, bar_width: f32) -> Vec<HistogramCell> {
    let mut sorted = *values;
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let max = sorted[2].max(1) as f32;
    let bar = width / 256.0;
    let mut cells = Vec::new();
    for (i, v) in values.iter().enumerate() {
        let h = (*v as f32 / max).min(1.0) * height;
        if h <= 0.0 {
            continue;
        }
        let x0 = left + i as f32 * bar;
        let x1 = x0 + bar_width;
        let full = h.floor();
        let part = h - full;
        let mut col = x0.floor();
        while col < x1 {
            let cover = (x1.min(col + 1.0) - x0.max(col)).clamp(0.0, 1.0);
            if cover > 0.0 {
                if full > 0.0 {
                    cells.push(HistogramCell { x: col as i32, from: 0.0, to: full, alpha: cover });
                }
                if part > 0.0 {
                    cells.push(HistogramCell { x: col as i32, from: full, to: full + 1.0, alpha: cover.min(part) });
                }
            }
            col += 1.0;
        }
    }
    cells
}

/// `AdjustmentEditor.Build`: the form for `settings`' kind, `changed` after every change. `histograms` are the image's
/// (`histogramSource`).
pub(crate) fn build(form: &mut FormView, settings: Rc<RefCell<AdjustmentSettings>>, changed: Changed, histograms: Option<[[i32; 256]; 4]>, host: Host, window: &mut Window, cx: &mut Context<FormView>) {
    let kind = settings.borrow().kind;
    // `Slider(label, key, min, max, default, step, format)`.
    let slider = |form: &mut FormView, label: Key, key: String, min: f64, max: f64, default: f64, step: f64, format: &'static str, window: &mut Window, cx: &mut Context<FormView>| -> usize {
        let cell = Rc::new(Cell::new(settings.borrow().get(&key, default as f32) as f64));
        let row = form.slider_decimal(tr(label), min, max, cell.clone(), step, format, window, cx);
        let (settings, changed) = (settings.clone(), changed.clone());
        form.on_change(row, move |_, _, cx| {
            settings.borrow_mut().set(&key, cell.get() as f32);
            changed(cx);
        });
        row
    };
    // `Check(label, key)`.
    let check = |form: &mut FormView, label: Key, key: &'static str| -> usize {
        let cell = Rc::new(Cell::new(settings.borrow().get(key, 0.0) > 0.0));
        let row = form.check(tr(label), cell.clone());
        let (settings, changed) = (settings.clone(), changed.clone());
        form.on_change(row, move |_, _, cx| {
            settings.borrow_mut().set(key, if cell.get() { 1.0 } else { 0.0 });
            changed(cx);
        });
        row
    };
    // `ColorRow(label)`: a 40 × 16 swatch button that opens the picker titled with the label.
    let color_row = |form: &mut FormView, label: Key| {
        let cell = Rc::new(Cell::new(settings.borrow().color));
        let (settings, changed, editor) = (settings.clone(), changed.clone(), host.editor);
        form.row(tr(label), move |_, _, cx| {
            let (settings, changed, cell2) = (settings.clone(), changed.clone(), cell.clone());
            let on_pick: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                settings.borrow_mut().color = cell2.get();
                changed(cx);
            });
            crate::edit_dialogs::color_button("pe-adjust-color", cell.clone(), tr(label).into(), editor, Some(on_pick), cx)
        });
    };
    // A combo that shows one group of rows at a time (`Build()` on `SelectionChanged`). The groups' rows come after
    // it, in a form of their own (section 1), `nested` in the combo's grid (`AddFull(form, inner)`) or beside it, and
    // are handed back through the returned cell.
    let grouped = |form: &mut FormView, label: Key, names: Vec<SharedString>, initial: usize, nested: bool| -> (Rc<Cell<usize>>, Rc<RefCell<Vec<Vec<usize>>>>) {
        let selected = Rc::new(Cell::new(initial));
        let row = form.combo(tr(label), names, selected.clone());
        let groups: Rc<RefCell<Vec<Vec<usize>>>> = Rc::default();
        let (for_change, chosen) = (groups.clone(), selected.clone());
        form.on_change(row, move |form, _, cx| show_groups(form, &for_change.borrow(), chosen.get(), cx));
        if nested { form.nested_section(1) } else { form.section(1) }
        (selected, groups)
    };
    match kind {
        AdjustmentKind::BrightnessContrast => {
            slider(form, s::AdjustmentEditor_BrightnessColon, "brightness".into(), -150.0, 150.0, 0.0, 1.0, "0", window, cx);
            slider(form, s::AdjustmentEditor_ContrastColon, "contrast".into(), -50.0, 100.0, 0.0, 1.0, "0", window, cx);
            check(form, s::AdjustmentEditor_UseLegacy, "legacy");
        }
        AdjustmentKind::Exposure => {
            slider(form, s::AdjustmentEditor_ExposureColon, "exposure".into(), -20.0, 20.0, 0.0, 0.01, "0.00", window, cx);
            slider(form, s::AdjustmentEditor_OffsetColon, "offset".into(), -0.5, 0.5, 0.0, 0.0001, "0.0000", window, cx);
            slider(form, s::AdjustmentEditor_GammaCorrectionColon, "gamma".into(), 0.01, 9.99, 1.0, 0.01, "0.00", window, cx);
        }
        AdjustmentKind::Vibrance => {
            slider(form, s::AdjustmentEditor_VibranceColon, "vibrance".into(), -100.0, 100.0, 0.0, 1.0, "0", window, cx);
            slider(form, s::AdjustmentEditor_SaturationColon, "saturation".into(), -100.0, 100.0, 0.0, 1.0, "0", window, cx);
        }
        AdjustmentKind::HueSaturation => {
            slider(form, s::AdjustmentEditor_HueColon, "hue".into(), -180.0, 180.0, 0.0, 1.0, "0", window, cx);
            slider(form, s::AdjustmentEditor_SaturationColon, "saturation".into(), -100.0, 100.0, 0.0, 1.0, "0", window, cx);
            slider(form, s::AdjustmentEditor_LightnessColon, "lightness".into(), -100.0, 100.0, 0.0, 1.0, "0", window, cx);
            check(form, s::AdjustmentEditor_Colorize, "colorize");
        }
        AdjustmentKind::ColorBalance => {
            // The tone combo, then the three sliders of the chosen tone (midtones at first).
            let ranges = ["shadows", "midtones", "highlights"];
            let names = vec![tr(s::AdjustmentEditor_Shadows).into(), tr(s::AdjustmentEditor_Midtones).into(), tr(s::AdjustmentEditor_Highlights).into()];
            let (selected, cell) = grouped(form, s::AdjustmentEditor_ToneColon, names, 1, true);
            let mut groups = Vec::new();
            for range in ranges {
                let rows = vec![
                    slider(form, s::AdjustmentEditor_CyanRedColon, format!("{range}.cr"), -100.0, 100.0, 0.0, 1.0, "0", window, cx),
                    slider(form, s::AdjustmentEditor_MagentaGreenColon, format!("{range}.mg"), -100.0, 100.0, 0.0, 1.0, "0", window, cx),
                    slider(form, s::AdjustmentEditor_YellowBlueColon, format!("{range}.yb"), -100.0, 100.0, 0.0, 1.0, "0", window, cx),
                ];
                groups.push(rows);
            }
            show_groups(form, &groups, selected.get(), cx);
            *cell.borrow_mut() = groups;
            form.section(0);
            check(form, s::AdjustmentEditor_PreserveLuminosity, "preserve");
        }
        AdjustmentKind::BlackAndWhite => {
            for (label, key, default) in [
                (s::AdjustmentEditor_RedsColon, "reds", 40.0),
                (s::AdjustmentEditor_YellowsColon, "yellows", 60.0),
                (s::AdjustmentEditor_GreensColon, "greens", 40.0),
                (s::AdjustmentEditor_CyansColon, "cyans", 60.0),
                (s::AdjustmentEditor_BluesColon, "blues", 20.0),
                (s::AdjustmentEditor_MagentasColon, "magentas", 80.0),
            ] {
                slider(form, label, key.into(), -200.0, 300.0, default, 1.0, "0", window, cx);
            }
            check(form, s::AdjustmentEditor_Tint, "tint");
            color_row(form, s::AdjustmentEditor_TintColorColon);
        }
        AdjustmentKind::PhotoFilter => {
            color_row(form, s::AdjustmentEditor_FilterColorColon);
            slider(form, s::AdjustmentEditor_DensityColon, "density".into(), 1.0, 100.0, 25.0, 1.0, "0", window, cx);
            check(form, s::AdjustmentEditor_PreserveLuminosity, "preserve");
        }
        AdjustmentKind::ChannelMixer => {
            let names = vec![tr(s::AdjustmentEditor_Red).into(), tr(s::AdjustmentEditor_Green).into(), tr(s::AdjustmentEditor_Blue).into()];
            let (selected, cell) = grouped(form, s::AdjustmentEditor_OutputChannelColon, names, 0, true);
            let mut groups = Vec::new();
            for output in ["r", "g", "b"] {
                let mut rows = Vec::new();
                for (label, source) in [(s::AdjustmentEditor_RedColon, "r"), (s::AdjustmentEditor_GreenColon, "g"), (s::AdjustmentEditor_BlueColon, "b"), (s::AdjustmentEditor_ConstantColon, "c")] {
                    let default = if output == source { 100.0 } else { 0.0 };
                    rows.push(slider(form, label, format!("{output}.{source}"), -200.0, 200.0, default, 1.0, "0", window, cx));
                }
                groups.push(rows);
            }
            show_groups(form, &groups, selected.get(), cx);
            *cell.borrow_mut() = groups;
            form.section(0);
            check(form, s::AdjustmentEditor_Monochrome, "monochrome");
        }
        AdjustmentKind::Posterize => {
            slider(form, s::AdjustmentEditor_LevelsColon, "levels".into(), 2.0, 255.0, 4.0, 1.0, "0", window, cx);
        }
        AdjustmentKind::Threshold => {
            if let Some(h) = histograms {
                form.full(move |_, _, _| histogram(h[0], 80.0));
            }
            slider(form, s::AdjustmentEditor_ThresholdLevelColon, "level".into(), 1.0, 255.0, 128.0, 1.0, "0", window, cx);
        }
        AdjustmentKind::GradientMap => {
            // `s.Gradient ??= GradientDefinition.CreateDefault(host.Foreground, host.Background)`.
            if settings.borrow().gradient.is_none() {
                settings.borrow_mut().gradient = Some(GradientDefinition::two_color(host.foreground, host.background, FOREGROUND_TO_BACKGROUND));
            }
            let (for_edit, changed_edit, editor) = (settings.clone(), changed.clone(), host.editor);
            form.full(move |_, _, cx| {
                let (settings, changed) = (for_edit.clone(), changed_edit.clone());
                div()
                    .flex()
                    .child(crate::controls::button("pe-adjust-edit-gradient", tr(s::AdjustmentEditor_EditGradientEllipsis), None).on_click(cx.listener(move |_, _, window, cx| {
                        let owner = window.window_handle();
                        let Some(initial) = settings.borrow().gradient.clone() else { return };
                        let (settings, changed) = (settings.clone(), changed.clone());
                        // After the press: the form may be in the editor's own window (the Properties panel).
                        cx.defer(move |cx| {
                            let _ = editor.update(cx, move |v, window, cx| {
                                v.edit_gradient_over(owner, initial, window, cx, move |_, g, _, cx| {
                                    settings.borrow_mut().gradient = Some(g);
                                    changed(cx);
                                });
                            });
                        });
                    })))
                    .into_any_element()
            });
            let reverse = Rc::new(Cell::new(settings.borrow().gradient.as_ref().is_some_and(|g| g.reverse)));
            let row = form.check(tr(s::AdjustmentEditor_Reverse), reverse.clone());
            let (settings, changed) = (settings.clone(), changed.clone());
            form.on_change(row, move |_, _, cx| {
                if let Some(g) = settings.borrow_mut().gradient.as_mut() {
                    g.reverse = reverse.get();
                }
                changed(cx);
            });
        }
        AdjustmentKind::SelectiveColor => {
            let names: Vec<SharedString> = [
                s::AdjustmentEditor_Reds,
                s::AdjustmentEditor_Yellows,
                s::AdjustmentEditor_Greens,
                s::AdjustmentEditor_Cyans,
                s::AdjustmentEditor_Blues,
                s::AdjustmentEditor_Magentas,
                s::AdjustmentEditor_Whites,
                s::AdjustmentEditor_Neutrals,
                s::AdjustmentEditor_Blacks,
            ]
            .iter()
            .map(|k| tr(*k).into())
            .collect();
            let (selected, cell) = grouped(form, s::AdjustmentEditor_ColorsColon, names, 0, true);
            let groups_keys = ["reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks"];
            let mut groups = Vec::new();
            for group in groups_keys {
                let mut rows = Vec::new();
                for (label, c) in [(s::AdjustmentEditor_CyanColon, "c"), (s::AdjustmentEditor_MagentaColon, "m"), (s::AdjustmentEditor_YellowColon, "y"), (s::AdjustmentEditor_BlackColon, "k")] {
                    rows.push(slider(form, label, format!("{group}.{c}"), -100.0, 100.0, 0.0, 1.0, "0", window, cx));
                }
                groups.push(rows);
            }
            show_groups(form, &groups, selected.get(), cx);
            *cell.borrow_mut() = groups;
            form.section(0);
        }
        AdjustmentKind::Levels => {
            // `LevelsEditor`: the channel, its histogram, its five sliders and Auto, 6 apart.
            let channels = ["rgb", "r", "g", "b"];
            let histograms = histograms.unwrap_or([[0; 256]; 4]);
            let names = vec!["RGB".into(), tr(s::AdjustmentEditor_Red).into(), tr(s::AdjustmentEditor_Green).into(), tr(s::AdjustmentEditor_Blue).into()];
            let (selected, cell) = grouped(form, s::AdjustmentEditor_ChannelColon, names, 0, false);
            // The histogram follows the channel.
            form.section(0);
            form.gap_before_next(6.0);
            let for_histogram = selected.clone();
            form.full(move |_, _, _| histogram(histograms[for_histogram.get().min(3)], 110.0));
            form.section(2);
            let mut groups = Vec::new();
            let mut sliders: Vec<(usize, String, f64)> = Vec::new();
            for channel in channels {
                let specs = [
                    (s::AdjustmentEditor_InputBlackColon, "inBlack", 0.0, 253.0, 0.0, 1.0, "0"),
                    (s::AdjustmentEditor_GammaColon, "gamma", 0.1, 9.99, 1.0, 0.01, "0.00"),
                    (s::AdjustmentEditor_InputWhiteColon, "inWhite", 2.0, 255.0, 255.0, 1.0, "0"),
                    (s::AdjustmentEditor_OutputBlackColon, "outBlack", 0.0, 255.0, 0.0, 1.0, "0"),
                    (s::AdjustmentEditor_OutputWhiteColon, "outWhite", 0.0, 255.0, 255.0, 1.0, "0"),
                ];
                let mut rows = Vec::new();
                for (label, key, min, max, default, step, format) in specs {
                    let key = format!("{channel}.{key}");
                    let row = slider(form, label, key.clone(), min, max, default, step, format, window, cx);
                    sliders.push((row, key, default));
                    rows.push(row);
                }
                // The inputs sit 6 under the histogram.
                form.set_gap_before(rows[0], 6.0);
                groups.push(rows);
            }
            show_groups(form, &groups, selected.get(), cx);
            *cell.borrow_mut() = groups;
            form.section(0);
            form.gap_before_next(6.0);
            // Auto: Auto Levels of the image per channel, into every channel's sliders.
            let (source, for_auto, changed_auto, sliders) = (host.source.clone(), settings.clone(), changed.clone(), Rc::new(sliders));
            form.full(move |_, _, cx| {
                let (source, settings, changed, sliders) = (source.clone(), for_auto.clone(), changed_auto.clone(), sliders.clone());
                div()
                    .flex()
                    .child(crate::controls::button("pe-adjust-auto", tr(s::AdjustmentEditor_Auto), None).on_click(cx.listener(move |form, _, window, cx| {
                        let Some(source) = &source else { return };
                        let computed = adjustments::auto_levels(source, true, 0.001);
                        {
                            let mut s = settings.borrow_mut();
                            for (key, value) in &computed.values {
                                s.set(key, *value);
                            }
                        }
                        for (row, key, default) in sliders.iter() {
                            let value = settings.borrow().get(key, *default as f32) as f64;
                            form.set_decimal(*row, value, window, cx);
                        }
                        changed(cx);
                    })))
                    .into_any_element()
            });
        }
        AdjustmentKind::Curves => {
            // `CurvesEditor`: the channel, the curve in its 1-px gray border, the hint and Reset Channel, 6 apart.
            let histogram = histograms.map(|h| h[0]).unwrap_or([0; 256]);
            let channel = Rc::new(Cell::new(0usize));
            let state = CurveState::default();
            let names = vec!["RGB".into(), tr(s::AdjustmentEditor_Red).into(), tr(s::AdjustmentEditor_Green).into(), tr(s::AdjustmentEditor_Blue).into()];
            let row = form.combo(tr(s::AdjustmentEditor_ChannelColon), names, channel.clone());
            // Another channel's points: a drag on this one's ends.
            let drag = state.drag.clone();
            form.on_change(row, move |_, _, cx| {
                drag.set(None);
                cx.notify();
            });
            // `CurveControl`'s constructor makes every channel's curve the identity where it has none.
            for c in 0..4 {
                curve_points(&mut settings.borrow_mut(), c);
            }
            form.gap_before_next(6.0);
            let (for_curve, for_channel, changed_curve) = (settings.clone(), channel.clone(), changed.clone());
            form.full(move |_, _, _| curve_control(for_curve.clone(), for_channel.clone(), histogram, changed_curve.clone(), state.clone()));
            form.gap_before_next(6.0);
            // A `TextBlock`: its line's height rounded up to device pixels (19 at 125%, where GPUI's line rounds to 18).
            form.full(|_, _, cx| div().text_size(px(11.0)).min_h(crate::controls::up(11.0 * sharex_ui::Theme::get(cx).line_height)).child(sharex_ui::line_text::wrapping(tr(s::AdjustmentEditor_CurvesHint))).into_any_element());
            form.gap_before_next(6.0);
            let (for_reset, reset_channel, changed_reset) = (settings.clone(), channel, changed.clone());
            form.full(move |_, _, cx| {
                let (settings, channel, changed) = (for_reset.clone(), reset_channel.clone(), changed_reset.clone());
                div()
                    .flex()
                    .child(crate::controls::button("pe-adjust-reset-channel", tr(s::AdjustmentEditor_ResetChannel), None).on_click(cx.listener(move |_, _, _, cx| {
                        use sharex_photo_editor::geometry::Point;
                        settings.borrow_mut().curves[channel.get()] = Some(vec![Point::new(0.0, 0.0), Point::new(255.0, 255.0)]);
                        cx.notify();
                        changed(cx);
                    })))
                    .into_any_element()
            });
        }
        AdjustmentKind::ColorLookup => {
            // `ColorLookupEditor`: the LUT's name and Load LUT...
            let name = Rc::new(RefCell::new(settings.borrow().lut.as_ref().map(|l| l.name.clone()).unwrap_or_else(|| tr(s::PropertiesPanel_None).to_string())));
            let (for_load, changed_load) = (settings.clone(), changed.clone());
            form.row(tr(s::ColorLookupEditor_LutFileColon), move |_, _, cx| {
                let (settings, changed, name) = (for_load.clone(), changed_load.clone(), name.clone());
                let label = name.borrow().clone();
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                    .child(crate::controls::button("pe-adjust-load-lut", tr(s::ColorLookupEditor_LoadLutEllipsis), None).on_click(cx.listener(move |_, _, window, cx| {
                        crate::dialogs::system_dialog_opened();
                        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(lut_types()).title(tr(s::ColorLookupEditor_LoadLut)), cx);
                        let owner = window.window_handle();
                        let (settings, changed, name) = (settings.clone(), changed.clone(), name.clone());
                        cx.spawn_in(window, async move |this, cx| {
                            let Some(path) = receiver.await.ok().and_then(|r| r.ok()).flatten().and_then(|p| p.into_iter().next()) else { return };
                            let loaded = sharex_ui::large_stack::spawn_fallible("photo-editor-load-lut", move || {
                                sharex_photo_editor::adjustment::ColorLut::load(&path).map_err(|e| e.to_string())
                            })
                            .await;
                            let _ = this.update(cx, |_, cx| match loaded {
                                Ok(lut) => {
                                    *name.borrow_mut() = lut.name.clone();
                                    settings.borrow_mut().lut = Some(lut);
                                    cx.notify();
                                    changed(cx);
                                }
                                Err(e) => {
                                    let text = tr(s::ColorLookupEditor_CouldNotLoad).replacen("{0}", &e, 1);
                                    crate::dialogs::message(owner, tr(s::Adjustments_ColorLookup).to_string(), text, |_| {}, cx);
                                }
                            });
                        })
                        .detach();
                    })))
                    .into_any_element()
            });
        }
        AdjustmentKind::ReplaceColor => replace_color_editor(form, settings.clone(), changed.clone(), &host, window, cx),
        AdjustmentKind::MatchColor => {
            // `MatchColorEditor`: the destination, the image options and the statistics, each its own form.
            let context = host.match_color.clone();
            form.full(|_, _, _| header_row(tr(s::MatchColorEditor_DestinationImage)));
            let label: SharedString = context.as_ref().map_or_else(|| " (, RGB/8)".to_string(), |c| c.label.clone()).into();
            form.row(tr(s::MatchColorEditor_TargetColon), move |_, _, _| div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone()).into_any_element());
            form.full(|_, _, _| hsep_row());
            form.full(|_, _, _| header_row(tr(s::EditorCommands_ImageOptions)));
            form.section(1);
            slider(form, s::MatchColorEditor_LuminanceColon, "luminance".into(), 1.0, 200.0, 100.0, 1.0, "0", window, cx);
            slider(form, s::MatchColorEditor_ColorIntensityColon, "intensity".into(), 1.0, 200.0, 100.0, 1.0, "0", window, cx);
            slider(form, s::MatchColorEditor_FadeColon, "fade".into(), 0.0, 100.0, 0.0, 1.0, "0", window, cx);
            check(form, s::MatchColorEditor_Neutralize, "neutralize");
            form.full(|_, _, _| hsep_row());
            form.full(|_, _, _| header_row(tr(s::MatchColorEditor_ImageStatistics)));
            form.section(2);
            form.column_to_form_end();
            match_statistics(form, settings.clone(), changed.clone(), &host, context, cx);
        }
        AdjustmentKind::HdrToning => {
            // `HdrToningEditor`: its own form in a scroll viewer at most 640 high.
            let histogram = histograms.map(|h| h[0]).unwrap_or([0; 256]);
            let (for_inner, changed_inner) = (settings.clone(), changed.clone());
            let inner = FormView::build(window, cx, move |inner, window, cx| hdr_editor(inner, for_inner, changed_inner, histogram, window, cx));
            let scroll = gpui::ScrollHandle::new();
            form.full(move |_, _, cx| {
                let content = div().id("pe-hdr-scroll").flex_1().max_h(px(640.0)).overflow_y_scroll().track_scroll(&scroll).child(inner.clone());
                sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().flex().child(content), &scroll, cx).into_any_element()
            });
        }
        _ => {
            // `AddFull(form, new TextBlock { Text = NoOptions })`.
            form.full(|_, _, _| div().child(tr(s::AdjustmentEditor_NoOptions)).into_any_element());
        }
    }
}

/// `MatchColorEditor.BuildStatistics`: the selection checks, the source document and layer, and the source's preview;
/// then the target measured (`MeasureTarget`).
fn match_statistics(form: &mut FormView, settings: Rc<RefCell<AdjustmentSettings>>, changed: Changed, host: &Host, context: Option<Rc<MatchContext>>, cx: &mut Context<FormView>) {
    let target = host.source.clone();
    let docs: Rc<[(u64, bool, Vec<(LayerId, SharedString)>)]> = context.iter().flat_map(|c| c.docs.iter().map(|d| (d.id, d.has_selection, d.layers.clone()))).collect();
    let (use_source, use_target) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let source_row = form.check(tr(s::MatchColorEditor_UseSourceSelection), use_source.clone());
    form.set_enabled(source_row, false, cx);
    let target_row = form.check(tr(s::MatchColorEditor_UseTargetSelection), use_target.clone());
    form.set_enabled(target_row, context.as_ref().is_some_and(|c| c.target_has_selection), cx);
    let names: Vec<SharedString> = std::iter::once(SharedString::from(tr(s::PropertiesPanel_None))).chain(context.iter().flat_map(|c| c.docs.iter().map(|d| d.name.clone()))).collect();
    let (doc_choice, layer_choice) = (Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)));
    let doc_row = form.combo(tr(s::MatchColorEditor_SourceColon), names, doc_choice.clone());
    let layer_row = form.combo(tr(s::MatchColorEditor_LayerColon), vec![tr(s::EditorCommands_Merged).into()], layer_choice.clone());
    form.set_enabled(layer_row, false, cx);
    // `_sourcePreview`: the thumbnail at its own size, centred, hidden until a source is measured. Hidden, its grid row
    // still has the form's row spacing above it (measured: the Preview check is 8 lower than without it).
    let preview: Rc<RefCell<crate::form::FormImage>> = Rc::default();
    let size = Rc::new(Cell::new((0.0f32, 0.0f32)));
    form.keep_image(preview.clone());
    let (for_row, for_size) = (preview.clone(), size.clone());
    form.full(move |_, window, _| {
        let mut shown = for_row.borrow_mut();
        shown.release(window);
        let Some(image) = shown.current() else { return div().into_any_element() };
        let (w, h) = for_size.get();
        div().flex_1().flex().justify_center().child(gpui::img(gpui::ImageSource::Render(image)).w(px(w)).h(px(h))).into_any_element()
    });

    // `MeasureSource`, then `_changed()`: the source is the editor's document, measured after the event.
    let editor = host.editor;
    let measure: Rc<dyn Fn(&mut FormView, &mut Context<FormView>)> = {
        let (settings, changed, docs, use_source, doc_choice, layer_choice) = (settings.clone(), changed.clone(), docs.clone(), use_source, doc_choice.clone(), layer_choice.clone());
        // The panel's own adjustment layer and its document.
        let own_layer = context.as_ref().filter(|c| c.live_target).and_then(|c| Some((c.target_doc, c.target_layer?)));
        Rc::new(move |_, cx| {
            settings.borrow_mut().set("hasSource", 0.0);
            preview.borrow_mut().set(None);
            cx.notify();
            let Some((doc_id, _, layers)) = doc_choice.get().checked_sub(1).and_then(|i| docs.get(i)).cloned() else {
                changed(cx);
                return;
            };
            let for_changed = changed.clone();
            let layer = layer_choice.get().checked_sub(1).and_then(|i| layers.get(i)).map(|(id, _)| *id);
            let (settings, changed, preview, size, use_source, form_view) = (settings.clone(), changed.clone(), preview.clone(), size.clone(), use_source.clone(), cx.entity().downgrade());
            // The Properties panel's editor edits the layer's own settings in C#, so `hasSource` is already cleared on
            // the layer when its document is flattened as the source: the same here.
            let own_layer = own_layer.filter(|(doc, _)| *doc == doc_id).map(|(_, layer)| (layer, settings.borrow().clone()));
            cx.defer(move |cx| {
                let measured = editor
                    .update(cx, |v, _, _| {
                        let entry = v.docs.iter_mut().find(|e| e.id == doc_id)?;
                        if let Some((id, current)) = own_layer
                            && let Some(LayerContent::Adjustment(a)) = entry.doc.find_layer_mut(id).map(|l| &mut l.content)
                        {
                            a.settings = current;
                        }
                        Some(measure_source(&entry.doc, layer, use_source.get()))
                    })
                    .ok()
                    .flatten();
                // The document was closed since the list was made: no source, as with None.
                let Some((statistics, thumbnail)) = measured else {
                    for_changed(cx);
                    return;
                };
                if let Some(statistics) = statistics {
                    color_match::store(&mut settings.borrow_mut(), "source", statistics);
                    settings.borrow_mut().set("hasSource", 1.0);
                }
                size.set((thumbnail.width() as f32, thumbnail.height() as f32));
                preview.borrow_mut().set(Some(crate::thumbnails::to_image(&thumbnail)));
                let _ = form_view.update(cx, |_, cx| cx.notify());
                changed(cx);
            });
        })
    };
    {
        let measure = measure.clone();
        form.on_change(source_row, move |form, _, cx| measure(form, cx));
    }
    {
        let (settings, changed, target, use_target) = (settings.clone(), changed.clone(), target.clone(), use_target);
        let (target_doc, live) = (context.as_ref().map(|c| c.target_doc), context.as_ref().is_some_and(|c| c.live_target));
        form.on_change(target_row, move |_, _, cx| {
            // The document's selection as it is now (and, in the Properties panel, the image as shown now), read from the
            // editor after the event.
            let (settings, changed, target, use_target) = (settings.clone(), changed.clone(), target.clone(), use_target.clone());
            cx.defer(move |cx| {
                let read = editor
                    .update(cx, |v, _, _| {
                        v.docs.iter().find(|e| Some(e.id) == target_doc).map(|e| {
                            let shown = if live { e.display.composite().map(|c| Rc::new(c.clone())) } else { None };
                            (e.doc.selection().cloned(), (e.doc.width(), e.doc.height()), shown)
                        })
                    })
                    .ok()
                    .flatten();
                let (mask, size, shown) = read.unwrap_or((None, (0, 0), None));
                let image = shown.or_else(|| target.clone());
                measure_target(&mut settings.borrow_mut(), image.as_deref(), mask.as_ref(), size, use_target.get());
                changed(cx);
            });
        });
    }
    {
        let (measure, docs, doc_choice, layer_choice) = (measure.clone(), docs, doc_choice, layer_choice);
        form.on_change(doc_row, move |form, _, cx| {
            let doc = doc_choice.get().checked_sub(1).and_then(|i| docs.get(i));
            // `useSource.IsEnabled`: a source with a selection; `RebuildLayers`: Merged and the source's layers.
            form.set_enabled(source_row, doc.is_some_and(|d| d.1), cx);
            let items = std::iter::once(SharedString::from(tr(s::EditorCommands_Merged))).chain(doc.iter().flat_map(|d| d.2.iter().map(|(_, name)| name.clone()))).collect();
            form.set_items(layer_row, items, cx);
            layer_choice.set(0);
            form.set_enabled(layer_row, doc.is_some(), cx);
            measure(form, cx);
        });
    }
    form.on_change(layer_row, move |form, _, cx| measure(form, cx));
    if measures_target_when_made(context.as_deref(), &settings.borrow()) {
        measure_target(&mut settings.borrow_mut(), target.as_deref(), None, (0, 0), false);
    }
}

/// Whether the editor measures the target as it is made (`MeasureTarget()` in the constructor). The Properties
/// panel's does only for a layer with no target statistics yet (D090): otherwise it would measure the image the layer
/// already adjusts and write over the layer's saved statistics with no history step; ticking Use Selection in Target
/// measures it.
fn measures_target_when_made(context: Option<&MatchContext>, settings: &AdjustmentSettings) -> bool {
    !context.is_some_and(|c| c.live_target) || settings.get("target.meanL", f32::NAN).is_nan()
}

/// How a sampled colour changes the samples (`ReplaceColorEditor.SampleMode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SampleMode {
    Replace,
    Add,
    Subtract,
}

/// `ReplaceColorEditor.ApplySample`: a colour sampled in `mode` into the settings' samples and excluded colours.
fn apply_sample(settings: &mut AdjustmentSettings, color: Color, mode: SampleMode) {
    // `List.Remove`: the first equal one.
    let remove = |list: &mut Vec<Color>| {
        if let Some(i) = list.iter().position(|c| *c == color) {
            list.remove(i);
        }
    };
    match mode {
        SampleMode::Add => {
            remove(&mut settings.excluded_colors);
            settings.sample_colors.push(color);
        }
        SampleMode::Subtract => {
            remove(&mut settings.sample_colors);
            if settings.sample_colors.is_empty() {
                settings.sample_colors.push(color);
            } else {
                settings.excluded_colors.push(color);
            }
        }
        SampleMode::Replace => {
            settings.sample_colors.clear();
            settings.excluded_colors.clear();
            settings.sample_colors.push(color);
        }
    }
}

/// The Result swatch: the last sample shifted by the hue, saturation and lightness (`RefreshVisuals`).
fn replace_result(settings: &AdjustmentSettings) -> Color {
    let sample = settings.sample_colors.last().copied().unwrap_or(Color::BLACK);
    let (r, g, b) = adjustments::shift_hsl(
        sample.r as f32 / 255.0,
        sample.g as f32 / 255.0,
        sample.b as f32 / 255.0,
        settings.get("hue", 0.0),
        settings.get("saturation", 0.0) / 100.0,
        settings.get("lightness", 0.0) / 100.0,
    );
    // `(byte)Math.Clamp(value * 255 + 0.5f, 0, 255)`.
    let byte = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    Color::rgb(byte(r), byte(g), byte(b))
}

/// `ReplaceColorEditor.CreateMask`: the affected area in grey, white fully replaced, black untouched.
fn replace_mask(image: &tiny_skia::Pixmap, settings: &AdjustmentSettings) -> tiny_skia::Pixmap {
    let mut mask = tiny_skia::Pixmap::new(image.width(), image.height()).expect("the thumbnail has a size");
    let range = settings.get("fuzziness", 40.0);
    // `Math.Max(1, v)` on floats: NaN wins.
    let range = if range.is_nan() { range } else { range.max(1.0) };
    let (samples, excluded) = (&settings.sample_colors, &settings.excluded_colors);
    for (source, target) in image.data().chunks_exact(4).zip(mask.data_mut().chunks_exact_mut(4)) {
        let pixel = sharex_photo_editor::color::load(source);
        let coverage = if pixel >> 24 != 0 {
            let (r, g, b, _) = sharex_photo_editor::color::unpack(pixel);
            adjustments::replace_coverage(r, g, b, samples, excluded, range)
        } else {
            0.0
        };
        let gray = (coverage * 255.0) as u32;
        sharex_photo_editor::color::store(target, 0xFF00_0000 | gray << 16 | gray << 8 | gray);
    }
    mask
}

/// The colour under a press at `(x, y)` in a `width` x `height` frame showing `source` (`GetPixel(...).WithAlpha(255)`).
fn sample_at(source: &tiny_skia::Pixmap, x: f32, y: f32, width: f32, height: f32) -> Color {
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    // In doubles, as Avalonia's `Point` is: in floats a whole-number product can land a column short.
    let px = ((x as f64 / width as f64 * sw as f64) as i32).clamp(0, sw - 1);
    let py = ((y as f64 / height as f64 * sh as f64) as i32).clamp(0, sh - 1);
    // `SKBitmap.GetPixel`: Skia's own unpremultiply table, which rounds differently from tiny-skia's `demultiply`.
    let i = (py as usize * source.width() as usize + px as usize) * 4;
    let c = sharex_photo_editor::imaging::filter_ops::skia_unpremultiply(sharex_photo_editor::color::load(&source.data()[i..i + 4]));
    Color::rgb(c.r, c.g, c.b)
}

/// The Replace Color preview's size: at most 240 on a side, never up, at least 1.
fn replace_preview_size(width: i32, height: i32) -> (i32, i32) {
    let scale = (240.0 / width.max(height) as f32).min(1.0);
    (((width as f32 * scale) as i32).max(1), ((height as f32 * scale) as i32).max(1))
}

/// A 40 x 18 swatch with a grey outline (`ReplaceColorEditor.Swatch`), rounded up as a desired size is (23 device
/// pixels high at 125%).
fn swatch(color: Color) -> gpui::Div {
    div().flex_none().w(crate::controls::up(40.0)).h(crate::controls::up(18.0)).scaled_border(1.0).border_color(hsla(sharex_theme::Rgba8::rgb(0x808080))).bg(hsla(sharex_theme::Rgba8 { r: color.r, g: color.g, b: color.b, a: color.a }))
}

/// `ReplaceColorEditor`: the sampling tools and colour, Fuzziness, the preview of the selection or the image (which
/// takes samples), then the replacement's hue, saturation and lightness and its result.
fn replace_color_editor(form: &mut FormView, settings: Rc<RefCell<AdjustmentSettings>>, changed: Changed, host: &Host, window: &mut Window, cx: &mut Context<FormView>) {
    if settings.borrow().sample_colors.is_empty() {
        settings.borrow_mut().sample_colors.push(host.foreground);
    }
    let mode = Rc::new(Cell::new(SampleMode::Replace));
    let show_image = Rc::new(Cell::new(false));
    let (source, live) = (host.source.clone(), host.live);
    let thumbnail = source.as_ref().map(|s| {
        let (w, h) = replace_preview_size(s.width() as i32, s.height() as i32);
        Rc::new(sharex_photo_editor::transforms::resize_image_pixels(s, w, h, sharex_photo_editor::resample::ResampleMethod::Bilinear))
    });
    // The image the preview shows, made again on every change (`RefreshPreview`).
    let shown: Rc<RefCell<crate::form::FormImage>> = Rc::default();
    form.keep_image(shown.clone());
    let refresh: Rc<dyn Fn(&mut Context<FormView>)> = {
        let (settings, thumbnail, shown, show_image) = (settings.clone(), thumbnail.clone(), shown.clone(), show_image.clone());
        Rc::new(move |cx| {
            if let Some(thumbnail) = &thumbnail {
                let image = if show_image.get() { crate::thumbnails::to_image(thumbnail) } else { crate::thumbnails::to_image(&replace_mask(thumbnail, &settings.borrow())) };
                shown.borrow_mut().set(Some(image));
            }
            cx.notify();
        })
    };
    // `Update`: the visuals, then `_changed()`.
    let update: Rc<dyn Fn(&mut Context<FormView>)> = {
        let (refresh, changed) = (refresh.clone(), changed.clone());
        Rc::new(move |cx| {
            refresh(cx);
            changed(cx);
        })
    };
    let add_slider = |form: &mut FormView, label: Key, key: &'static str, min: f64, max: f64, default: f64, window: &mut Window, cx: &mut Context<FormView>| {
        let cell = Rc::new(Cell::new(settings.borrow().get(key, default as f32) as f64));
        let row = form.slider_decimal(tr(label), min, max, cell.clone(), 1.0, "0", window, cx);
        let (settings, update) = (settings.clone(), update.clone());
        form.on_change(row, move |_, _, cx| {
            settings.borrow_mut().set(key, cell.get() as f32);
            update(cx);
        });
    };

    // The buttons and radio buttons are tab stops, in this order: the three eyedroppers, the colour, Selection, Image.
    let focus: Rc<[gpui::FocusHandle; 6]> = Rc::new(std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
    form.full(|_, _, _| header_row(tr(s::ReplaceColorEditor_Selection)));
    // The sample row: the three eyedroppers, then the colour, which opens the picker.
    {
        let (settings, mode, update, editor, focus) = (settings.clone(), mode.clone(), update.clone(), host.editor, focus.clone());
        form.full(move |_, _, cx| {
            let current = mode.get();
            let palette = crate::controls::editor_palette(cx);
            let tool = |id: &'static str, tip: Key, suffix: Option<&'static str>, this: SampleMode, cx: &mut Context<FormView>| {
                let mode = mode.clone();
                // `Button.icon`: the 16 px eyedropper (and its sign) with 4 around it, the checked one filled.
                let button = div()
                    .id(id)
                    .track_focus(&focus[this as usize])
                    .flex_none()
                    .h(px(24.0))
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .flex()
                    .items_center()
                    .text_color(hsla(sharex_theme::photo_editor::colors::TEXT))
                    .when(current == this, |d| d.bg(hsla(sharex_theme::photo_editor::colors::SELECTED)))
                    .when(current != this, |d| d.hover(|s| s.bg(hsla(sharex_theme::photo_editor::colors::HOVER))))
                    .tip_styled(tr(tip), crate::window::tooltip_style())
                    .child(sharex_ui::icon(sharex_icons::photo_editor::EYEDROPPER, 16.0, sharex_theme::photo_editor::colors::TEXT))
                    .children(suffix)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        mode.set(this);
                        cx.notify();
                    }));
                sharex_ui::focus::tab_stop(button, true, &palette)
            };
            let sample = settings.borrow().sample_colors.last().copied().unwrap_or(Color::BLACK);
            let (for_pick, update) = (settings.clone(), update.clone());
            let color = crate::controls::button_frame("pe-replace-sample", tr(s::ReplaceColorEditor_SelectColorTip), None)
                .track_focus(&focus[3])
                .px(px(2.0))
                .tip_styled(tr(s::ReplaceColorEditor_SelectColorTip), crate::window::tooltip_style())
                .child(swatch(sample))
                .on_click(cx.listener(move |_, _, window, cx| {
                    let (owner, view, settings, update) = (window.window_handle(), cx.entity().downgrade(), for_pick.clone(), update.clone());
                    let add = crate::color_panels::add_to_swatches(editor);
                    let initial = settings.borrow().sample_colors.last().copied().unwrap_or(Color::BLACK);
                    crate::color_picker::pick_color_with_swatches(owner, initial, tr(s::EditorCommands_Color), Some(add), move |picked, cx| {
                        let Some(c) = picked else { return };
                        apply_sample(&mut settings.borrow_mut(), c, SampleMode::Replace);
                        let _ = view.update(cx, |_, cx| update(cx));
                    }, cx);
                }));
            let color = sharex_ui::focus::tab_stop(color, true, &palette);
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(tool("pe-replace-pick", s::ReplaceColorEditor_EyedropperTip, None, SampleMode::Replace, cx))
                .child(tool("pe-replace-add", s::ReplaceColorEditor_AddToSampleTip, Some("+"), SampleMode::Add, cx))
                .child(tool("pe-replace-subtract", s::ReplaceColorEditor_SubtractFromSampleTip, Some("-"), SampleMode::Subtract, cx))
                .child(div().ml(px(12.0)).mr(px(2.0)).child(tr(s::EditorCommands_ColorColon)))
                .child(color)
                .into_any_element()
        });
    }
    form.section(1);
    add_slider(form, s::EditorCommands_FuzzinessColon, "fuzziness", 0.0, 200.0, 40.0, window, cx);
    if let (Some(source), Some(thumbnail)) = (source, thumbnail) {
        let (settings, mode, update, refresh, shown, show_image, focus, editor) = (settings.clone(), mode, update.clone(), refresh.clone(), shown, show_image, focus, host.editor);
        let bounds: Rc<Cell<gpui::Bounds<gpui::Pixels>>> = Rc::default();
        form.full(move |_, window, cx| {
            let (w, h) = (thumbnail.width() as f32, thumbnail.height() as f32);
            shown.borrow_mut().release(window);
            let for_bounds = bounds.clone();
            let (settings, mode, update, source, bounds) = (settings.clone(), mode.clone(), update.clone(), source.clone(), bounds.clone());
            // The frame: black under the image, the cross cursor; a press samples (Shift adds, Alt subtracts).
            let frame = div()
                .id("pe-replace-preview")
                .relative()
                .flex_none()
                // Its size rounds up as a desired size does: 135 is 203 device pixels at 150%.
                .w(crate::controls::up(w))
                .h(crate::controls::up(h))
                .bg(gpui::black())
                .cursor(gpui::CursorStyle::Crosshair)
                .tip_styled(tr(s::ReplaceColorEditor_ClickToSample), crate::window::tooltip_style())
                .child(gpui::canvas(move |b, _, _| for_bounds.set(b), |_, _, _, _| {}).absolute().size_full())
                .children(shown.borrow().current().map(|image| gpui::img(gpui::ImageSource::Render(image)).absolute().inset_0().size_full()))
                .on_any_mouse_down(cx.listener(move |_, e: &gpui::MouseDownEvent, _, cx| {
                    let b = bounds.get();
                    let (x, y, w, h) = (f32::from(e.position.x - b.origin.x), f32::from(e.position.y - b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                    let this = if e.modifiers.shift { SampleMode::Add } else if e.modifiers.alt { SampleMode::Subtract } else { mode.get() };
                    cx.stop_propagation();
                    if !live {
                        apply_sample(&mut settings.borrow_mut(), sample_at(&source, x, y, w, h), this);
                        update(cx);
                        return;
                    }
                    // The Properties panel: the active document's image as shown now, read from the editor after the
                    // event (its window is busy with it).
                    let (settings, update, source, form_view) = (settings.clone(), update.clone(), source.clone(), cx.entity().downgrade());
                    cx.defer(move |cx| {
                        let shown = editor.update(cx, |v, _, _| v.active.and_then(|i| v.docs[i].display.composite().map(|c| sample_at(c, x, y, w, h)))).ok().flatten();
                        apply_sample(&mut settings.borrow_mut(), shown.unwrap_or_else(|| sample_at(&source, x, y, w, h)), this);
                        let _ = form_view.update(cx, |_, cx| update(cx));
                    });
                }));
            let radio = |id: &'static str, label: Key, on: bool, image: bool, cx: &mut Context<FormView>| {
                let (show_image, refresh) = (show_image.clone(), refresh.clone());
                let palette = crate::controls::editor_palette(cx);
                let accent = palette.accent_border;
                let glyph = div().flex_none().size(px(14.0)).rounded_full().flex().items_center().justify_center().map(|d| {
                    if on { d.bg(hsla(accent)).child(div().size(px(6.0)).rounded_full().bg(gpui::black())) } else { d.scaled_border(1.0).border_color(hsla(sharex_theme::Rgba8::rgb(0x8A8A8A))) }
                });
                // A radio button 22 high (rounded up: 28 device pixels at 125%), its 14 px circle centred in a 20 px
                // box 2 before the text (measured).
                let radio = div()
                    .id(id)
                    .track_focus(&focus[if image { 5 } else { 4 }])
                    .h(crate::controls::up(22.0))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .text_color(hsla(sharex_theme::photo_editor::colors::WHITE))
                    .child(div().flex_none().w(px(20.0)).flex().justify_center().child(glyph))
                    .child(tr(label))
                    // `IsCheckedChanged` of Image: a press on the checked one changes nothing.
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if show_image.get() != image {
                            show_image.set(image);
                            refresh(cx);
                        }
                    }));
                sharex_ui::focus::tab_stop(radio, true, &palette)
            };
            let on_image = show_image.get();
            // `StackPanel { Spacing = 6 }`: the frame, then the two radio buttons centred 16 apart. Its height is the
            // unrounded sum rounded up: 169 + 7.5 + 28 is 205 device pixels at 125%, a pixel under the radios.
            let scale = window.scale_factor();
            let sizes = [f32::from(crate::controls::up(h)), f32::from(crate::controls::up(22.0))];
            let (gaps, extent) = sharex_ui::layout_round::stack(&sizes, 6.0, scale);
            let trailing = (extent - sizes.iter().sum::<f32>() - gaps[0]).max(0.0);
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(gaps[0]))
                .pb(px(trailing))
                .child(frame)
                .child(div().flex().gap(px(16.0)).child(radio("pe-replace-selection", s::ReplaceColorEditor_Selection, !on_image, false, cx)).child(radio("pe-replace-image", s::ReplaceColorEditor_Image, on_image, true, cx)))
                .into_any_element()
        });
    }
    form.full(|_, _, _| hsep_row());
    form.full(|_, _, _| header_row(tr(s::ReplaceColorEditor_Replacement)));
    form.section(2);
    add_slider(form, s::AdjustmentEditor_HueColon, "hue", -180.0, 180.0, 0.0, window, cx);
    add_slider(form, s::AdjustmentEditor_SaturationColon, "saturation", -100.0, 100.0, 0.0, window, cx);
    add_slider(form, s::AdjustmentEditor_LightnessColon, "lightness", -100.0, 100.0, 0.0, window, cx);
    {
        let settings = settings.clone();
        form.row(tr(s::ReplaceColorEditor_ResultColon), move |_, _, _| div().flex().items_center().child(swatch(replace_result(&settings.borrow()))).into_any_element());
    }
    refresh(cx);
}

/// A `TextBlock.header`: semibold, #EDEDED.
fn header_row(text: &'static str) -> AnyElement {
    div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(hsla(sharex_theme::photo_editor::colors::HEADER_TEXT)).child(text).into_any_element()
}

/// A `Border.hsep`: a 1 px divider 4 in from each side and 4 above and below. Its height rounds up as a desired size
/// does, and the fill covers it: 2 device rows at 125% and 150% (#1407), where GPUI would round 1.25 down to 1.
fn hsep_row() -> AnyElement {
    div().flex_1().mx(px(4.0)).my(px(4.0)).h(crate::controls::up(1.0)).bg(hsla(sharex_theme::photo_editor::colors::DIVIDER)).into_any_element()
}

/// Fluent's `Expander`: a 48-high header with the text and a chevron, the content under it while open.
fn expander(open: Rc<Cell<bool>>, header: &'static str, content: AnyElement, cx: &mut Context<FormView>) -> AnyElement {
    let is_open = open.get();
    let border = hsla(sharex_theme::Rgba8::rgb(0x565656));
    let head = div()
        .id("pe-expander-header")
        .h(px(48.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .justify_between()
        .group("pe-expander")
        .bg(hsla(sharex_theme::Rgba8::rgb(0x262626)))
        .hover(|s| s.bg(hsla(sharex_theme::Rgba8::rgb(0x0A0A0A))))
        .scaled_border(1.0)
        .border_color(border)
        .rounded(px(4.0))
        .when(is_open, |d| d.rounded_b(px(0.0)))
        .child(header)
        .child(div().w(px(32.0)).h(px(32.0)).rounded(px(4.0)).group_hover("pe-expander", |s| s.bg(hsla(sharex_theme::Rgba8::rgb(0x222222)))).flex().items_center().justify_center().child(sharex_ui::icon(if is_open { sharex_icons::app::CHEVRON_UP } else { sharex_icons::app::CHEVRON_DOWN }, 20.0, sharex_theme::photo_editor::colors::TEXT)))
        .on_click(cx.listener(move |_, _, _, cx| {
            open.set(!open.get());
            cx.notify();
        }));
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(head)
        .when(is_open, |d| d.child(div().scaled_border(1.0).border_t_0().border_color(hsla(sharex_theme::Rgba8::rgb(0x5B5B5B))).rounded_b(px(4.0)).pl(px(8.0)).pt(px(4.0)).pb(px(8.0)).child(content)))
        .into_any_element()
}

/// `HdrToningEditor`: the preset and the method, then the method's controls: Local Adaptation's sections and toning
/// curve, Exposure and Gamma's sliders, or "No options".
fn hdr_editor(form: &mut FormView, settings: Rc<RefCell<AdjustmentSettings>>, changed: Changed, histogram: [i32; 256], window: &mut Window, cx: &mut Context<FormView>) {
    use sharex_photo_editor::imaging::hdr_toning::{self, PRESETS};
    let add_slider = |form: &mut FormView, label: Key, key: &'static str, min: f64, max: f64, default: f64, step: f64, format: &'static str, window: &mut Window, cx: &mut Context<FormView>| -> usize {
        let cell = Rc::new(Cell::new(settings.borrow().get(key, default as f32) as f64));
        let row = form.slider_decimal(tr(label), min, max, cell.clone(), step, format, window, cx);
        let (settings, changed) = (settings.clone(), changed.clone());
        form.on_change(row, move |_, _, cx| {
            settings.borrow_mut().set(key, cell.get() as f32);
            changed(cx);
        });
        row
    };
    // The preset and the method.
    let preset = Rc::new(Cell::new(0usize));
    let preset_row = form.combo(tr(s::HdrToningEditor_PresetColon), PRESETS.iter().map(|p| p.name().into()).collect(), preset.clone());
    // `(HdrMethod)(int)settings.Get("method")`: a value outside the four selects the first in the combo
    // (`Math.Max(0, FindIndex)`), and `Rebuild`'s switch shows "No options" for it.
    let raw = settings.borrow().get("method", 0.0) as i32;
    let known = (0..4).contains(&raw);
    let method = Rc::new(Cell::new(if known { raw as usize } else { 0 }));
    let shown_group = if known { raw as usize } else { 1 };
    let method_names = vec![
        tr(s::HdrToningEditor_LocalAdaptation).into(),
        tr(s::HdrToningEditor_EqualizeHistogram).into(),
        tr(s::HdrToningEditor_ExposureAndGamma).into(),
        tr(s::HdrToningEditor_HighlightCompression).into(),
    ];
    let method_row = form.combo(tr(s::HdrToningEditor_MethodColon), method_names, method.clone());
    form.full(|_, _, _| hsep_row());
    // Local Adaptation.
    let mut local = Vec::new();
    local.push(form.full(|_, _, _| header_row(tr(s::HdrToningEditor_EdgeGlow))));
    form.section(1);
    let radius = add_slider(form, s::HdrToningEditor_RadiusColon, "radius", 1.0, 500.0, 300.0, 1.0, "0", window, cx);
    let strength = add_slider(form, s::HdrToningEditor_StrengthColon, "strength", 0.1, 4.0, 0.52, 0.01, "0.00", window, cx);
    let smooth = Rc::new(Cell::new(settings.borrow().get("smoothEdges", 0.0) > 0.0));
    let smooth_row = form.check(tr(s::HdrToningEditor_SmoothEdges), smooth.clone());
    {
        let (settings, changed, smooth) = (settings.clone(), changed.clone(), smooth.clone());
        form.on_change(smooth_row, move |_, _, cx| {
            settings.borrow_mut().set("smoothEdges", if smooth.get() { 1.0 } else { 0.0 });
            changed(cx);
        });
    }
    local.extend([radius, strength, smooth_row]);
    form.section(0);
    local.push(form.full(|_, _, _| header_row(tr(s::HdrToningEditor_ToneAndDetail))));
    form.section(2);
    let gamma = add_slider(form, s::AdjustmentEditor_GammaColon, "gamma", 0.1, 2.0, 1.0, 0.01, "0.00", window, cx);
    let exposure = add_slider(form, s::AdjustmentEditor_ExposureColon, "exposure", -5.0, 5.0, 0.0, 0.01, "0.00", window, cx);
    let detail = add_slider(form, s::HdrToningEditor_DetailColon, "detail", -100.0, 300.0, 30.0, 1.0, "0", window, cx);
    local.extend([gamma, exposure, detail]);
    form.section(0);
    local.push(form.full(|_, _, _| header_row(tr(s::HdrToningEditor_Advanced))));
    form.section(3);
    let shadow = add_slider(form, s::HdrToningEditor_ShadowColon, "shadow", -100.0, 100.0, 0.0, 1.0, "0", window, cx);
    let highlight = add_slider(form, s::HdrToningEditor_HighlightColon, "highlight", -100.0, 100.0, 0.0, 1.0, "0", window, cx);
    let vibrance = add_slider(form, s::AdjustmentEditor_VibranceColon, "vibrance", -100.0, 100.0, 0.0, 1.0, "0", window, cx);
    let saturation = add_slider(form, s::AdjustmentEditor_SaturationColon, "saturation", -100.0, 100.0, 20.0, 1.0, "0", window, cx);
    local.extend([shadow, highlight, vibrance, saturation]);
    form.section(0);
    // The toning curve in an expander, closed at first; `CurveControl`'s constructor makes curve 0 the identity where
    // it has none, when Local Adaptation is built.
    if shown_group == 0 {
        curve_points(&mut settings.borrow_mut(), 0);
    }
    let open = Rc::new(Cell::new(false));
    let (for_expander, state, for_curve, changed_curve) = (open.clone(), CurveState::default(), settings.clone(), changed.clone());
    local.push(form.full(move |_, _, cx| {
        let (settings, changed) = (for_curve.clone(), changed_curve.clone());
        let curve = curve_control(settings.clone(), Rc::new(Cell::new(0)), histogram, changed.clone(), state.clone());
        let reset = crate::controls::button("pe-hdr-reset-curve", tr(s::HdrToningEditor_ResetCurve), None).on_click(cx.listener(move |_, _, _, cx| {
            use sharex_photo_editor::geometry::Point;
            settings.borrow_mut().curves[0] = Some(vec![Point::new(0.0, 0.0), Point::new(255.0, 255.0)]);
            cx.notify();
            changed(cx);
        }));
        let content = div().flex().flex_col().gap(px(6.0)).child(curve).child(div().flex().child(reset)).into_any_element();
        expander(for_expander.clone(), tr(s::HdrToningEditor_ToningCurveAndHistogram), content, cx)
    }));
    // Exposure and Gamma.
    form.section(4);
    let global_exposure = add_slider(form, s::AdjustmentEditor_ExposureColon, "globalExposure", -20.0, 20.0, 0.0, 0.01, "0.00", window, cx);
    let global_gamma = add_slider(form, s::AdjustmentEditor_GammaColon, "globalGamma", 0.01, 9.99, 1.0, 0.01, "0.00", window, cx);
    form.section(0);
    // The others: `TextBlock.dim`.
    let none = form.full(|_, _, _| div().text_color(hsla(sharex_theme::photo_editor::colors::TEXT_DIM)).child(tr(s::HdrToningEditor_NoOptions)).into_any_element());
    let groups = vec![local, vec![none], vec![global_exposure, global_gamma], vec![none]];
    show_groups(form, &groups, shown_group, cx);
    let groups = Rc::new(groups);
    {
        let (settings, changed, groups, open) = (settings.clone(), changed.clone(), groups, open.clone());
        form.on_change(method_row, move |form, _, cx| {
            let chosen = method.get();
            settings.borrow_mut().set("method", chosen as f32);
            // `Rebuild`: a new expander, closed, and a new curve control.
            open.set(false);
            if chosen == 0 {
                curve_points(&mut settings.borrow_mut(), 0);
            }
            show_groups(form, &groups, chosen, cx);
            changed(cx);
        });
    }
    // A preset sets Local Adaptation's sliders and resets the curve; the method stays.
    let sliders: Vec<(usize, &'static str)> = vec![(radius, "radius"), (strength, "strength"), (gamma, "gamma"), (exposure, "exposure"), (detail, "detail"), (shadow, "shadow"), (highlight, "highlight"), (vibrance, "vibrance"), (saturation, "saturation")];
    form.on_change(preset_row, move |form, window, cx| {
        hdr_toning::apply_preset(&mut settings.borrow_mut(), preset.get());
        for (row, key) in &sliders {
            let value = settings.borrow().get(key, 0.0) as f64;
            form.set_decimal(*row, value, window, cx);
        }
        smooth.set(settings.borrow().get("smoothEdges", 0.0) > 0.0);
        open.set(false);
        cx.notify();
        changed(cx);
    });
}

/// Shows the rows of group `chosen` and hides the other groups' rows (a row in several groups shows when one of them
/// is chosen).
fn show_groups(form: &mut FormView, groups: &[Vec<usize>], chosen: usize, cx: &mut Context<FormView>) {
    let shown = groups.get(chosen).cloned().unwrap_or_default();
    for rows in groups {
        for r in rows {
            form.set_visible(*r, shown.contains(r), cx);
        }
    }
}

/// The image's histograms for an editor (`Adjustments.Histogram(source)`).
pub(crate) fn histograms_of(pixmap: &tiny_skia::Pixmap) -> [[i32; 256]; 4] {
    adjustments::histogram(pixmap, None)
}

/// The filter an adjustment previews and commits with: a copy of the settings applied to the region.
pub(crate) fn filter_for(settings: &AdjustmentSettings) -> crate::preview_session::Filter {
    let snapshot = settings.clone();
    Arc::new(move |input: &tiny_skia::Pixmap| {
        let mut copy = input.clone();
        let area = RectI::from_xywh(0, 0, copy.width() as i32, copy.height() as i32);
        adjustments::apply(&snapshot, &mut copy, area, None);
        copy
    })
}

impl PhotoEditorWindow {
    /// Image > Adjustments > a kind with a dialog (`AdjustmentDialogAsync`).
    pub(crate) fn adjustment_dialog(&mut self, kind: AdjustmentKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let Some(doc) = self.active_doc() else { return };
        let name = kind.name().to_string();
        let match_color = if kind == AdjustmentKind::MatchColor { self.match_context(false) } else { None };
        let mut host = Host { editor: handle, foreground: self.foreground, background: self.background, source: None, match_color, live: false };
        let settings = Rc::new(RefCell::new(AdjustmentSettings::new(kind)));
        let layer = doc.active();
        // An adjustment layer of the kind is edited in the Properties panel.
        if let Some(LayerContent::Adjustment(a)) = layer.map(|l| &l.content)
            && a.settings.kind == kind
        {
            self.dock.show("properties");
            cx.notify();
            return;
        }
        // On a smart object the editor (with no preview) makes a smart filter.
        if let Some(LayerContent::SmartObject(smart)) = layer.map(|l| &l.content) {
            let source = histograms_of(smart.source.pixmap());
            host.source = Some(Rc::new(smart.source.pixmap().clone()));
            let (for_form, host2) = (settings.clone(), host);
            // The smart object the dialog was opened on (C#'s captured `smart`), whichever document is active at OK.
            let (doc_id, layer_id) = (self.active_doc_id(), layer.map(|l| l.id()));
            crate::dialogs::show(
                handle.into(),
                name.clone(),
                move |window, cx| FormView::build(window, cx, move |form, window, cx| build(form, for_form, Rc::new(|_| {}), Some(source), host2, window, cx)).into(),
                460.0,
                None,
                move |ok, cx| {
                    if !ok {
                        return;
                    }
                    let _ = handle.update(cx, |v, _, cx| {
                        let Some(entry) = v.docs.iter_mut().find(|e| Some(e.id) == doc_id) else { return };
                        let doc = &mut entry.doc;
                        let Some(LayerContent::SmartObject(smart)) = layer_id.and_then(|id| doc.find_layer_mut(id)).map(|l| &mut l.content) else { return };
                        let filter = sharex_photo_editor::imaging::smart_filters::create_adjustment(&name, &settings.borrow(), smart.filters.len());
                        let history = tr(s::EditorCommands_SmartFilterHistory).replacen("{0}", &filter.name, 1);
                        smart.filters.push(filter);
                        doc.notify_structure_changed();
                        doc.invalidate(None);
                        doc.commit(&history);
                        cx.notify();
                    });
                },
                cx,
            );
            return;
        }
        let layer = match crate::doc_commands::editable_raster(doc, tr(s::EditorCommands_ActionApplyAdjustment)) {
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        let source = self.with_tools(window, cx, |_, h| h.sample_image(false));
        let histograms = histograms_of(&source);
        host.source = Some(Rc::new(source));
        if !self.begin_preview(layer, 0, window, cx) {
            return;
        }
        let preview_on = Rc::new(Cell::new(true));
        let changed: Changed = {
            let settings = settings.clone();
            Rc::new(move |cx| {
                let filter = filter_for(&settings.borrow());
                // After the event: the editor may be the one handling it (the first preview, the gradient editor's
                // answer), and a window being updated takes no other update.
                cx.defer(move |cx| {
                    let _ = handle.update(cx, move |v, window, cx| v.preview(filter, window, cx));
                });
            })
        };
        let (for_form, for_changed, for_preview) = (settings.clone(), changed.clone(), preview_on);
        crate::dialogs::show(
            handle.into(),
            name.clone(),
            move |window, cx| {
                FormView::build(window, cx, move |form, window, cx| {
                    build(form, for_form, for_changed.clone(), Some(histograms), host, window, cx);
                    // `StackPanelWith(editor, preview)`: the Preview check 10 under the editor (and the room it leaves).
                    form.panel_gap_before_next(10.0 + trailing_gap(kind));
                    let row = form.check(tr(s::EditorCommands_Preview), for_preview.clone());
                    let (on, changed) = (for_preview.clone(), for_changed.clone());
                    form.on_change(row, move |_, _, cx| {
                        let enabled = on.get();
                        let _ = handle.update(cx, |v, _, _| {
                            if let Some(session) = v.preview_session.as_mut() {
                                session.preview_enabled = enabled;
                            }
                        });
                        changed(cx);
                    });
                })
                .into()
            },
            480.0,
            None,
            move |ok, cx| {
                let _ = handle.update(cx, |v, window, cx| {
                    if ok {
                        let filter = filter_for(&settings.borrow());
                        v.commit_preview(filter, name, window, cx);
                    } else {
                        v.cancel_preview(cx);
                    }
                });
            },
            cx,
        );
        // `session.Preview(Filter())`.
        changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_line_covers_the_device_pixels_beside_its_edge_as_skia_draws_it() {
        // Measured on the C# Curves dialog: the quarter lines are two columns at #383838, #404040 and #464646 at 100%,
        // 125% and 150%, that is 60-alpha white over #1E1E1E at a half, about 0.64 and 0.75.
        assert_eq!(pen_coverage(64.0, 1.0), vec![(63, 0.5), (64, 0.5)]);
        assert_eq!(pen_coverage(80.0, 1.25), vec![(79, 0.625), (80, 0.625)]);
        assert_eq!(pen_coverage(96.0, 1.5), vec![(95, 0.75), (96, 0.75)]);
        // Off a pixel edge it reaches a third pixel.
        assert_eq!(pen_coverage(96.5, 1.5), vec![(95, 0.25), (96, 1.0), (97, 0.25)]);
    }

    #[test]
    fn histogram_bars_are_antialiased_as_skia_fills_them() {
        // 448 device px wide: bars 1.75 wide, every count the same, so every bar is the box's full 10 rows.
        let cells = histogram_cells(&[5; 256], 448.0, 10.0, 0.0, 1.75);
        // Bar 0 covers column 0 and 3/4 of column 1; bar 1 the last 1/4 of column 1, columns 2 and 3 to 0.5.
        assert_eq!(&cells[..2], &[HistogramCell { x: 0, from: 0.0, to: 10.0, alpha: 1.0 }, HistogramCell { x: 1, from: 0.0, to: 10.0, alpha: 0.75 }]);
        assert_eq!(&cells[2..5], &[
            HistogramCell { x: 1, from: 0.0, to: 10.0, alpha: 0.25 },
            HistogramCell { x: 2, from: 0.0, to: 10.0, alpha: 1.0 },
            HistogramCell { x: 3, from: 0.0, to: 10.0, alpha: 0.5 },
        ]);
        // A bar 2.5 rows tall: two full rows and half of the third; an empty level draws nothing.
        let mut values = [0; 256];
        values[0] = 4;
        values[1] = 4;
        values[2] = 4;
        values[3] = 1;
        let cells = histogram_cells(&values, 256.0, 10.0, 0.0, 1.0);
        let bar3: Vec<_> = cells.iter().filter(|c| c.x == 3).copied().collect();
        assert_eq!(bar3, [HistogramCell { x: 3, from: 0.0, to: 2.0, alpha: 1.0 }, HistogramCell { x: 3, from: 2.0, to: 3.0, alpha: 0.5 }]);
        assert!(cells.iter().all(|c| c.x < 4));
        // Where a partly covered column meets the partial top row, the smaller coverage: column 1 is 3/4 of bar 0,
        // whose top row is 1/2 covered.
        let mut values = [0; 256];
        values[0] = 1;
        values[1] = 4;
        values[2] = 4;
        values[3] = 4;
        let cells = histogram_cells(&values, 448.0, 10.0, 0.0, 1.75);
        let top: Vec<_> = cells.iter().filter(|c| c.from == 2.0).take(2).copied().collect();
        assert_eq!(top, [HistogramCell { x: 0, from: 2.0, to: 3.0, alpha: 0.5 }, HistogramCell { x: 1, from: 2.0, to: 3.0, alpha: 0.5 }]);
    }

    #[test]
    fn the_lut_picker_lists_lut_files_then_all() {
        let types = lut_types();
        assert_eq!(types.len(), 2);
        assert_eq!(types[0].name, tr(s::ColorLookupEditor_LutFiles));
        assert_eq!(types[0].pattern(), "*.cube;*.3dl");
        assert_eq!(types[1], sharex_ui::open_dialog::all_files());
    }

    #[test]
    fn curves_start_as_the_identity_and_own_editors_leave_room() {
        use sharex_photo_editor::geometry::Point;
        let mut s = AdjustmentSettings::new(AdjustmentKind::Curves);
        s.curves[2] = Some(vec![Point::new(10.0, 20.0)]);
        // A missing curve, or one of fewer than two points, is the identity (`CurveControl`'s constructor).
        assert_eq!(*curve_points(&mut s, 2), vec![Point::new(0.0, 0.0), Point::new(255.0, 255.0)]);
        assert_eq!(curve_points(&mut s, 0).len(), 2);
        assert_eq!(trailing_gap(AdjustmentKind::Levels), 8.0);
        assert_eq!(trailing_gap(AdjustmentKind::HueSaturation), 0.0);
        assert_eq!(dialog_kind("image.adjust.Curves"), Some(AdjustmentKind::Curves));
        assert_eq!(dialog_kind("image.adjust.Invert"), None);
    }

    #[test]
    fn the_panels_match_color_editor_keeps_the_layers_target_statistics() {
        let context = |live_target| MatchContext { target_doc: 1, target_layer: None, label: String::new(), target_has_selection: false, live_target, docs: Vec::new() };
        let mut s = AdjustmentSettings::new(AdjustmentKind::MatchColor);
        // A layer with no target statistics yet is measured, as C# measures it.
        assert!(measures_target_when_made(Some(&context(true)), &s));
        color_match::store(&mut s, "target", color_match::Statistics::default());
        assert!(measures_target_when_made(None, &s));
        assert!(measures_target_when_made(Some(&context(false)), &s));
        assert!(!measures_target_when_made(Some(&context(true)), &s));
    }

    #[test]
    fn replace_color_samples_replace_add_and_subtract() {
        let (red, blue, green) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255), Color::rgb(0, 255, 0));
        let mut s = AdjustmentSettings::new(AdjustmentKind::ReplaceColor);
        apply_sample(&mut s, red, SampleMode::Replace);
        apply_sample(&mut s, blue, SampleMode::Add);
        assert_eq!((s.sample_colors.clone(), s.excluded_colors.clone()), (vec![red, blue], vec![]));
        // Subtracting drops the colour from the samples and, while samples are left, excludes it.
        apply_sample(&mut s, blue, SampleMode::Subtract);
        apply_sample(&mut s, green, SampleMode::Subtract);
        assert_eq!((s.sample_colors.clone(), s.excluded_colors.clone()), (vec![red], vec![blue, green]));
        // Adding an excluded colour takes it out of the excluded ones.
        apply_sample(&mut s, green, SampleMode::Add);
        assert_eq!((s.sample_colors.clone(), s.excluded_colors.clone()), (vec![red, green], vec![blue]));
        // Subtracting the last sample keeps it as the only one.
        let mut one = AdjustmentSettings::new(AdjustmentKind::ReplaceColor);
        apply_sample(&mut one, red, SampleMode::Subtract);
        assert_eq!((one.sample_colors.clone(), one.excluded_colors.clone()), (vec![red], vec![]));
        apply_sample(&mut s, blue, SampleMode::Replace);
        assert_eq!((s.sample_colors.clone(), s.excluded_colors.clone()), (vec![blue], vec![]));
        assert_eq!(dialog_kind("image.adjust.ReplaceColor"), Some(AdjustmentKind::ReplaceColor));
    }

    #[test]
    fn replace_color_result_mask_and_sampling() {
        let mut s = AdjustmentSettings::new(AdjustmentKind::ReplaceColor);
        s.sample_colors.push(Color::rgb(255, 0, 0));
        assert_eq!(replace_result(&s), Color::rgb(255, 0, 0));
        s.set("hue", 120.0);
        assert_eq!(replace_result(&s), Color::rgb(0, 255, 0));
        s.set("hue", 0.0);
        s.set("lightness", -100.0);
        assert_eq!(replace_result(&s), Color::rgb(0, 0, 0));
        let mut image = tiny_skia::Pixmap::new(3, 1).unwrap();
        image.pixels_mut()[0] = tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        image.pixels_mut()[1] = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        let mask = replace_mask(&image, &s);
        // The sample white, another colour and a transparent pixel black, all opaque.
        assert_eq!(mask.pixel(0, 0).unwrap().red(), 255);
        assert_eq!(mask.pixel(1, 0).unwrap().red(), 0);
        assert_eq!((mask.pixel(2, 0).unwrap().red(), mask.pixel(2, 0).unwrap().alpha()), (0, 255));
        // A press maps the frame onto the image, kept inside it.
        assert_eq!(sample_at(&image, 0.5, 0.5, 3.0, 1.0), Color::rgb(255, 0, 0));
        assert_eq!(sample_at(&image, 1.5, 0.2, 3.0, 1.0), Color::rgb(0, 0, 255));
        assert_eq!(sample_at(&image, 9.0, 9.0, 3.0, 1.0), Color::rgb(0, 0, 0));
        // A semi-transparent pixel unpremultiplied as `GetPixel` does it (Skia's table): 11 at alpha 22 is 127, where
        // rounding the division gives 128.
        let mut faint = tiny_skia::Pixmap::new(1, 1).unwrap();
        faint.pixels_mut()[0] = tiny_skia::PremultipliedColorU8::from_rgba(11, 11, 11, 22).unwrap();
        assert_eq!(sample_at(&faint, 0.0, 0.0, 1.0, 1.0), Color::rgb(127, 127, 127));
        // 63 of 240 over 480 columns is column 126 in doubles (125 in floats).
        let mut wide = tiny_skia::Pixmap::new(480, 1).unwrap();
        wide.pixels_mut()[126] = tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap();
        assert_eq!(sample_at(&wide, 63.0, 0.0, 240.0, 1.0), Color::rgb(255, 255, 255));
        assert_eq!(replace_preview_size(640, 400), (240, 150));
        assert_eq!(replace_preview_size(100, 50), (100, 50));
    }

    #[test]
    fn the_match_color_source_preview_fits_in_128() {
        assert_eq!(thumbnail_size(640, 480), (128, 96));
        assert_eq!(thumbnail_size(100, 40), (100, 40));
        assert_eq!(thumbnail_size(1000, 3), (128, 1));
        assert_eq!(thumbnail_size(3, 129), (2, 128));
        assert_eq!(dialog_kind("image.adjust.MatchColor"), Some(AdjustmentKind::MatchColor));
    }

    #[test]
    fn match_color_measures_the_target_over_its_selection_only_at_the_documents_size() {
        let mut target = tiny_skia::Pixmap::new(2, 1).unwrap();
        target.pixels_mut()[0] = tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        target.pixels_mut()[1] = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        let selection = sharex_photo_editor::surface::Mask::from_data(2, 1, vec![255, 0]);
        let measured = |size, on| {
            let mut s = AdjustmentSettings::new(AdjustmentKind::MatchColor);
            measure_target(&mut s, Some(&target), Some(&selection), size, on);
            (s.get("target.meanA", 0.0), s.get("target.deviationA", 0.0))
        };
        let whole = measured((2, 1), false);
        // Over the selection: the red pixel alone, so no spread.
        let selected = measured((2, 1), true);
        assert!(whole.1 > 1.0 && selected.1 < 0.1 && selected.0 > whole.0, "{whole:?} {selected:?}");
        // An image of another size than the document (a smart object's source) is measured whole.
        assert_eq!(measured((4, 4), true), whole);
    }

    #[test]
    fn a_dragged_curve_point_stays_between_close_neighbours() {
        assert_eq!(drag_x(50.0, 1.0, 254.0), 50.0);
        assert_eq!(drag_x(-3.0, 1.0, 254.0), 1.0);
        // Neighbours less than 2 apart, where C# throws (D089): the upper bound.
        assert_eq!(drag_x(10.0, 0.0, -1.0), -1.0);
        assert_eq!(drag_x(10.0, 256.0, 255.0), 255.0);
    }
}
