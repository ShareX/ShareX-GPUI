//! The Artboard tool (`Tools/ArtboardTool.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, bitmap_too_large, drag_rect, push_history};
use crate::color::Color;
use crate::document::format1;
use crate::geometry::{Matrix, Point, Rect, RectI};
use crate::layer::{Layer, LayerContent, LayerId};
use crate::resample::ResampleMethod;
use crate::transforms;

/// The size presets (`Strings.GradientEditorDialog_Custom` for none).
fn size_presets() -> [(String, (i32, i32)); 7] {
    [
        (tr(s::GradientEditorDialog_Custom).into(), (0, 0)),
        ("1920 × 1080 (HD)".into(), (1920, 1080)),
        ("1280 × 720".into(), (1280, 720)),
        (tr(s::ArtboardTool_SizeSquare).into(), (1080, 1080)),
        (tr(s::ArtboardTool_SizePhone).into(), (390, 844)),
        (tr(s::ArtboardTool_SizeTablet).into(), (820, 1180)),
        ("595 × 842 (A4)".into(), (595, 842)),
    ]
}

/// `SKRect.Intersect(a, b) != SKRect.Empty`: SkiaSharp intersects rectangles that only touch, and only the all-zero
/// result counts as empty.
fn intersects(a: Rect, b: Rect) -> bool {
    if !(a.left <= b.right && a.right >= b.left && a.top <= b.bottom && a.bottom >= b.top) {
        return false;
    }
    Rect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom)) != Rect::EMPTY
}

fn artboards(host: &dyn EditorHost) -> Vec<(LayerId, RectI)> {
    let Some(doc) = host.document() else { return Vec::new() };
    doc.all_layers().into_iter().filter_map(|l| Some((l.id(), l.as_group()?.artboard_bounds?))).collect()
}

/// The Artboard tool (`ArtboardTool`): drags out an artboard (or places one of the preset size with a click), and
/// moves an artboard by its title bar.
pub struct ArtboardTool {
    start: Point,
    current: Point,
    creating: bool,
    /// Shift at the last move, for the preview.
    shift: bool,
    moving: Option<LayerId>,
    applied: Point,
    pub background_color: Color,
    /// Width and height; zero for none.
    pub preset_size: (i32, i32),
}

impl Default for ArtboardTool {
    fn default() -> Self {
        Self {
            start: Point::default(),
            current: Point::default(),
            creating: false,
            shift: false,
            moving: None,
            applied: Point::default(),
            background_color: Color::WHITE,
            preset_size: (0, 0),
        }
    }
}

impl ArtboardTool {
    /// The artboard whose title bar or body is under the pointer, the top one first (`HitArtboardTitle`).
    fn hit_artboard_title(&self, host: &dyn EditorHost, input: &ToolInput) -> Option<LayerId> {
        let view = host.view()?;
        let title_height = 20.0 / view.zoom as f32;
        let p = input.doc;
        artboards(host)
            .into_iter()
            .rev()
            .find(|(_, b)| p.x >= b.left as f32 && p.x <= b.right as f32 && p.y >= b.top as f32 - title_height && p.y <= b.bottom as f32)
            .map(|(id, _)| id)
    }

    /// `CreateArtboard`: a new artboard on top that takes in the active top-level layer when it overlaps, with the
    /// canvas grown to hold it.
    pub fn create_artboard(&mut self, host: &mut dyn EditorHost, bounds: RectI) {
        let number = artboards(host).len() + 1;
        let background = host.background();
        let Some(doc) = host.document() else { return };
        // The canvas grows to cover the artboard, which zoomed out can be drawn at a size no bitmap has.
        let wide = |r: RectI| (r.left as i64, r.top as i64, r.right as i64 - r.left as i64, r.bottom as i64 - r.top as i64);
        let content = RectI::union(transforms::content_bounds(doc), doc.bounds());
        if !transforms::union_fits(wide(content), wide(bounds)) {
            bitmap_too_large(host, tr(s::ArtboardTool_NewArtboard));
            return;
        }
        let Some(doc) = host.document_mut() else { return };
        let mut artboard = Layer::group(format1(tr(s::ArtboardTool_ArtboardNumber), number));
        if let LayerContent::Group(g) = &mut artboard.content {
            g.artboard_bounds = Some(bounds);
            g.artboard_background = self.background_color;
        }
        let artboard_id = artboard.id();
        let root = doc.root().id();
        let active = doc.active_layer.and_then(|id| doc.find_layer(id));
        let take_in = active.filter(|a| {
            let artboard = a.as_group().is_some_and(|g| g.is_artboard());
            let background = matches!(a.content, LayerContent::Raster(_)) && a.is_background;
            !artboard
                && !background
                && doc.parent_of(a.id()) == Some(root)
                && intersects(a.content_bounds(), bounds.to_rect())
        });
        let take_in = take_in.map(|a| a.id());
        doc.add_to_group(root, artboard, None);
        if let Some(id) = take_in {
            doc.move_to_group(id, artboard_id, None);
        }
        doc.select_only(artboard_id);
        doc.notify_structure_changed();
        // Grow the canvas if the artboard extends beyond it.
        let all = transforms::content_bounds(doc);
        let (w, h) = (doc.width(), doc.height());
        if all != doc.bounds() && (all.left < 0 || all.top < 0 || all.right > w || all.bottom > h) {
            let (dx, dy) = (-all.left.min(0), -all.top.min(0));
            transforms::apply_matrix(
                doc,
                &Matrix::translation(dx as f32, dy as f32),
                w.max(all.right) + dx,
                h.max(all.bottom) + dy,
                ResampleMethod::NearestNeighbor,
                Some(background),
                true,
            );
        }
        push_history(host, tr(s::ArtboardTool_NewArtboard));
        host.invalidate_canvas(None);
    }
}

impl Tool for ArtboardTool {
    fn id(&self) -> ToolId {
        ToolId::Artboard
    }
    fn name(&self) -> &'static str {
        tr(s::ArtboardTool_Name)
    }
    fn hint(&self) -> &'static str {
        tr(s::ArtboardTool_Hint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.moving = self.hit_artboard_title(host, input);
        self.start = input.doc;
        self.current = input.doc;
        self.applied = Point::default();
        if let Some(id) = self.moving {
            host.document_mut().unwrap().select_only(id);
            host.refresh_panels();
            return;
        }
        self.shift = input.shift();
        self.creating = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document_mut() else { return };
        if let Some(id) = self.moving {
            let delta = Point::new((input.doc.x - self.start.x).round_ties_even(), (input.doc.y - self.start.y).round_ties_even());
            let step = delta - self.applied;
            if let Some(layer) = doc.find_layer_mut(id) {
                layer.translate(step.x, step.y);
            }
            self.applied = delta;
            host.invalidate_canvas(None);
            return;
        }
        if !self.creating {
            return;
        }
        self.current = input.doc;
        self.shift = input.shift();
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() {
            return;
        }
        if self.moving.take().is_some() {
            if self.applied != Point::default() {
                push_history(host, tr(s::ArtboardTool_MoveArtboard));
            }
            return;
        }
        if !self.creating {
            return;
        }
        self.creating = false;
        let mut r = drag_rect(self.start, self.current, input.shift(), false);
        if r.width() < 4.0 || r.height() < 4.0 {
            if self.preset_size.0 <= 0 {
                return;
            }
            r = Rect::from_xywh(self.start.x, self.start.y, self.preset_size.0 as f32, self.preset_size.1 as f32);
        }
        self.create_artboard(host, r.round());
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.creating {
            overlay.rect(drag_rect(self.start, self.current, self.shift, false), OverlayPen::Accent);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let presets = size_presets();
        let selected = presets.iter().position(|(_, v)| *v == self.preset_size).unwrap_or(0);
        vec![
            ToolOption::Combo {
                id: "size",
                label: Some(tr(s::PropertiesPanel_SizeColon).into()),
                items: presets.into_iter().map(|(t, _)| t).collect(),
                selected,
                width: 170.0,
                tooltip: None,
            },
            ToolOption::ColorButton { id: "background", tooltip: tr(s::ArtboardTool_BackgroundTip).into(), value: self.background_color, allow_none: false, none: false },
            ToolOption::button("add", tr(s::ArtboardTool_AddNewArtboard)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("size", OptionValue::Index(i)) => {
                if let Some(&(_, size)) = size_presets().get(i) {
                    self.preset_size = size;
                }
            }
            ("background", OptionValue::Color(Some(c))) => self.background_color = c,
            ("add", _) => {
                let Some(doc) = host.document() else { return };
                let size = if self.preset_size.0 > 0 { self.preset_size } else { (1000.min(doc.width()), 1000.min(doc.height())) };
                let right = artboards(host).iter().map(|(_, b)| b.right).max().unwrap_or(-100);
                self.create_artboard(host, RectI::from_xywh(right + 100, 0, size.0, size.1));
            }
            _ => {}
        }
    }

}
