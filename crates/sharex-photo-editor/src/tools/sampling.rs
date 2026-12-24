//! The Eyedropper and Color Sampler tools (`Tools/SamplingTools.cs`).

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::view::ScreenPoint;
use super::{EditorHost, OptionValue, Overlay, OverlayItem, Tool, ToolCursor, ToolId, ToolInput, ToolOption, format1, push_history, zoom};
use crate::color::Color;
use crate::geometry::{Point, PointI};
use crate::imaging::{color_math, image_ops};
use crate::items::ColorSamplerPoint;

/// The sample sizes the Eyedropper offers (`Tools_PointSample`, then the averages).
const EYEDROPPER_SIZES: [i32; 7] = [1, 3, 5, 11, 31, 51, 101];
const SAMPLER_SIZES: [i32; 3] = [1, 3, 5];

fn sample_size_items(sizes: &[i32]) -> Vec<String> {
    sizes.iter().map(|&n| if n == 1 { tr(s::Tools_PointSample).to_string() } else { format1(tr(s::Tools_SampleAverage), n) }).collect()
}

/// `Combo`'s selected index: the item equal to the value, or the first.
fn index_of(sizes: &[i32], value: i32) -> usize {
    sizes.iter().position(|&n| n == value).unwrap_or(0)
}

/// The Eyedropper (`EyedropperTool`): picks the foreground colour (the background with Alt) while dragging, with
/// the sampling ring around the pointer.
pub struct EyedropperTool {
    preview: Option<Color>,
    /// The colour before this drag, which the ring shows below the new one.
    replaced: Color,
    position: Point,
    dragging: bool,
    background: bool,
    pub sample_size: i32,
    pub all_layers: bool,
    pub show_ring: bool,
    /// The host's sample image of the current layer, taken once a drag: it is document-sized, and a drag samples on
    /// every pointer move.
    held: Option<tiny_skia::Pixmap>,
}

impl Default for EyedropperTool {
    fn default() -> Self {
        Self { preview: None, replaced: Color::BLACK, position: Point::default(), dragging: false, background: false, sample_size: 1, all_layers: true, show_ring: true, held: None }
    }
}

impl EyedropperTool {
    fn sample(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let p = input.doc_pixel();
        let c = if self.all_layers { self.sample_at(host, p) } else { self.sample_held(host, p) };
        let Some(c) = c else { return };
        self.preview = Some(c);
        self.position = input.doc;
        if self.background {
            host.set_background(c);
        } else {
            host.set_foreground(c);
        }
        host.set_status(Some(format!("R: {}  G: {}  B: {}  #{}", c.r, c.g, c.b, color_math::to_hex(c, false))));
        host.invalidate_overlay();
    }

    /// The colour under a document pixel (`SampleAt`): from the canvas's composite for all layers, else from the
    /// host's sample image. `None` outside the document.
    pub fn sample_at(&self, host: &dyn EditorHost, p: PointI) -> Option<Color> {
        if !host.document()?.bounds().contains(p) {
            return None;
        }
        if self.all_layers
            && let Some(composite) = host.composite()
        {
            return Some(image_ops::sample_average(composite, p.x, p.y, self.sample_size));
        }
        let sample = host.sample_image(self.all_layers);
        Some(image_ops::sample_average(&sample, p.x, p.y, self.sample_size))
    }

    /// [`EyedropperTool::sample_at`] for the current layer, from the sample image taken once this drag.
    fn sample_held(&mut self, host: &dyn EditorHost, p: PointI) -> Option<Color> {
        if !host.document()?.bounds().contains(p) {
            return None;
        }
        let sample = self.held.get_or_insert_with(|| host.sample_image(false));
        Some(image_ops::sample_average(sample, p.x, p.y, self.sample_size))
    }
}

/// The points of an arc (`ArcGeometry`): 41 points from `start` to `end` degrees.
fn arc(center: ScreenPoint, radius: f64, start: f64, end: f64) -> Vec<ScreenPoint> {
    (0..=40)
        .map(|i| {
            let a = (start + (end - start) * i as f64 / 40.0) * std::f64::consts::PI / 180.0;
            ScreenPoint::new(center.x + a.cos() * radius, center.y + a.sin() * radius)
        })
        .collect()
}

impl Tool for EyedropperTool {
    fn id(&self) -> ToolId {
        ToolId::Eyedropper
    }
    fn name(&self) -> &'static str {
        tr(s::SamplingTools_EyedropperTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::SamplingTools_EyedropperHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Eyedropper
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.dragging = true;
        self.background = input.alt();
        self.replaced = if self.background { host.background() } else { host.foreground() };
        self.held = None;
        self.sample(host, input);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.dragging {
            self.sample(host, input);
        }
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.dragging = false;
        self.preview = None;
        self.held = None;
        host.invalidate_overlay();
    }

    /// The ring: a grey band, the new colour on the top half and the colour it replaces on the bottom (C# shows the new
    /// one there too, as the sample has set it already).
    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging || !self.show_ring {
            return;
        }
        let Some(c) = self.preview else { return };
        let center = overlay.to_screen(self.position);
        let previous = self.replaced;
        overlay.items.push(OverlayItem::Ring { center, radius: 46.0, color: Color::rgb(128, 128, 128), width: 22.0 });
        overlay.items.push(OverlayItem::Polyline { points: arc(center, 46.0, 180.0, 360.0), color: Color::rgb(c.r, c.g, c.b), width: 18.0 });
        overlay.items.push(OverlayItem::Polyline { points: arc(center, 46.0, 0.0, 180.0), color: Color::rgb(previous.r, previous.g, previous.b), width: 18.0 });
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::combo(
                "size",
                Some(tr(s::Tools_SampleSizeColon)),
                sample_size_items(&EYEDROPPER_SIZES),
                index_of(&EYEDROPPER_SIZES, self.sample_size),
                140.0,
            ),
            ToolOption::combo(
                "layers",
                Some(tr(s::SamplingTools_SampleColon)),
                vec![tr(s::SamplingTools_CurrentLayer).into(), tr(s::EditorCommands_AllLayers).into()],
                self.all_layers as usize,
                130.0,
            ),
            ToolOption::check("ring", s::SamplingTools_ShowSamplingRing, self.show_ring),
        ]
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("size", OptionValue::Index(i)) if i < EYEDROPPER_SIZES.len() => self.sample_size = EYEDROPPER_SIZES[i],
            ("layers", OptionValue::Index(i)) if i < 2 => self.all_layers = i == 1,
            ("ring", OptionValue::Bool(v)) => self.show_ring = v,
            _ => {}
        }
    }
}

/// The Color Sampler (`ColorSamplerTool`): places up to ten sampler points on pixel centres; drag one to move it,
/// Alt-click to delete it. The Info panel reads them.
pub struct ColorSamplerTool {
    /// The index of the sampler being dragged.
    dragging: Option<usize>,
    /// Whether the drag moved it.
    moved: bool,
    /// The Info panel's sample size (the tool keeps it, as C# does).
    pub sample_size: i32,
}

impl Default for ColorSamplerTool {
    fn default() -> Self {
        Self { dragging: None, moved: false, sample_size: 1 }
    }
}

/// A point on the centre of the document pixel under `p`.
fn pixel_centre(p: Point) -> Point {
    Point::new(p.x.floor() + 0.5, p.y.floor() + 0.5)
}

/// The first point within 8 screen units of `p` (`Hit`).
pub(crate) fn hit_point<'a>(host: &dyn EditorHost, points: impl Iterator<Item = &'a Point>, p: Point) -> Option<usize> {
    let zoom = zoom(host);
    points.into_iter().position(|q| (Point::distance(*q, p) as f64 * zoom) < 8.0)
}

impl Tool for ColorSamplerTool {
    fn id(&self) -> ToolId {
        ToolId::ColorSampler
    }
    fn name(&self) -> &'static str {
        tr(s::SamplingTools_ColorSamplerTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::SamplingTools_ColorSamplerHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        let hit = hit_point(host, doc.samplers.iter().map(|s| &s.position), input.doc);
        if let Some(i) = hit {
            if input.alt() {
                host.document_mut().unwrap().samplers.remove(i);
                push_history(host, tr(s::SamplingTools_DeleteColorSampler));
                host.invalidate_overlay();
            } else {
                self.dragging = Some(i);
                self.moved = false;
            }
            return;
        }
        if doc.samplers.len() >= 10 {
            host.show_message(tr(s::SamplingTools_MaxSamplers).into());
            return;
        }
        host.document_mut().unwrap().samplers.push(ColorSamplerPoint { position: pixel_centre(input.doc) });
        push_history(host, tr(s::SamplingTools_ColorSampler));
        host.invalidate_overlay();
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(i) = self.dragging else { return };
        self.moved = true;
        let Some(sampler) = host.document_mut().and_then(|d| d.samplers.get_mut(i)) else { return };
        sampler.position = pixel_centre(input.doc);
        host.invalidate_overlay();
        host.refresh_panels();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.dragging.take().is_none() || !self.moved {
            return;
        }
        push_history(host, tr(s::SamplingTools_MoveColorSampler));
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::combo(
                "size",
                Some(tr(s::Tools_SampleSizeColon)),
                sample_size_items(&SAMPLER_SIZES),
                index_of(&SAMPLER_SIZES, self.sample_size),
                130.0,
            ),
            ToolOption::button("clear", tr(s::AnnotationTools_ClearAll)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("size", OptionValue::Index(i)) if i < SAMPLER_SIZES.len() => self.sample_size = SAMPLER_SIZES[i],
            ("clear", _) => {
                let Some(doc) = host.document_mut() else { return };
                if doc.samplers.is_empty() {
                    return;
                }
                doc.samplers.clear();
                push_history(host, tr(s::SamplingTools_ClearColorSamplers));
                host.invalidate_overlay();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::view::DocumentView;
    use super::*;

    #[test]
    fn the_ring_shows_the_color_before_the_drag() {
        let mut image = crate::surface::new_pixmap(8, 8);
        image.fill(tiny_skia::Color::from_rgba8(200, 0, 0, 255));
        let mut host = TestHost::new(image);
        let mut tool = EyedropperTool::default();
        tool.pointer_down(&mut host, &at(4.0, 4.0));
        let view = DocumentView::new(8, 8);
        let mut overlay = Overlay::new(&view);
        tool.draw_overlay(&host, &mut overlay);
        let colors: Vec<Color> = overlay.items.iter().filter_map(|i| if let OverlayItem::Polyline { color, .. } = i { Some(*color) } else { None }).collect();
        assert_eq!(colors, [Color::rgb(200, 0, 0), Color::BLACK]);
    }
}
