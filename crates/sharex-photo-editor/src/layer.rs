//! Layers (`Core/Layer.cs`, `RasterLayer.cs`, `GroupLayer.cs`).
//!
//! A layer is plain data: the properties every layer has, and its content by kind. Groups own their children, so the
//! document is one tree of values; the C# `Parent` pointer becomes a lookup on the document
//! ([`crate::PhotoDocument::parent_of`]). Cloning a layer is the C# `CloneShared`: the same identity, pixels shared
//! until written. [`Layer::duplicate`] is the C# `Duplicate`: a new identity and pixels of its own.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::blend::LayerBlendMode;
use crate::color::Color;
use crate::geometry::{PointI, Rect, RectI, round_i};
use crate::kinds::{AdjustmentContent, FillContent, FrameContent, SmartObjectContent};
use crate::shape::ShapeContent;
use crate::style::LayerStyle;
use crate::surface::{Mask, Surface, copy_into, new_pixmap};
use crate::text::TextContent;

/// A layer's identity, shared by the history copies of the same layer (`Layer.Id`).
pub type LayerId = u64;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn next_id() -> LayerId {
    NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// The kind of a layer (`LayerKind`), in the C# declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LayerKind {
    Raster,
    Text,
    Shape,
    Group,
    Adjustment,
    Fill,
    SmartObject,
    Frame,
}

impl LayerKind {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [LayerKind; 8] = [LayerKind::Raster, LayerKind::Text, LayerKind::Shape, LayerKind::Group, LayerKind::Adjustment, LayerKind::Fill, LayerKind::SmartObject, LayerKind::Frame];

    /// The C# enum member name, which the project file stores.
    pub fn id(self) -> &'static str {
        match self {
            LayerKind::Raster => "Raster",
            LayerKind::Text => "Text",
            LayerKind::Shape => "Shape",
            LayerKind::Group => "Group",
            LayerKind::Adjustment => "Adjustment",
            LayerKind::Fill => "Fill",
            LayerKind::SmartObject => "SmartObject",
            LayerKind::Frame => "Frame",
        }
    }
}

/// A pixel layer (`RasterLayer`).
#[derive(Clone, Debug)]
pub struct RasterContent {
    pub surface: Surface,
    /// Position of the surface's top-left pixel in document coordinates.
    pub offset: PointI,
}

impl RasterContent {
    pub fn surface_bounds(&self) -> RectI {
        RectI::from_xywh(self.offset.x, self.offset.y, self.surface.width(), self.surface.height())
    }

    /// Grows the surface so that a document rectangle is backed by pixels, and makes it writable
    /// (`RasterLayer.EnsureCovers`).
    pub fn ensure_covers(&mut self, document_rect: RectI) {
        let current = self.surface_bounds();
        let union = RectI::union(current, document_rect);
        if union == current {
            self.surface.make_mut();
            return;
        }
        let mut grown = new_pixmap(union.width(), union.height());
        copy_into(&mut grown, self.surface.pixmap(), current.left - union.left, current.top - union.top);
        self.surface = Surface::from_pixmap(grown);
        self.offset = PointI::new(union.left, union.top);
    }

    /// Bounds of the non-transparent pixels in document coordinates (`RasterLayer.GetOpaqueBounds`).
    pub fn opaque_bounds(&self) -> RectI {
        let mut local = self.surface.opaque_bounds();
        if local.is_empty() {
            return RectI::EMPTY;
        }
        local.offset(self.offset.x, self.offset.y);
        local
    }
}

/// A group of layers, which can be an artboard (`GroupLayer`).
#[derive(Clone, Debug)]
pub struct GroupContent {
    /// Bottom to top.
    pub children: Vec<Layer>,
    pub expanded: bool,
    /// When set, the group is an artboard that clips its content and has its own background.
    pub artboard_bounds: Option<RectI>,
    pub artboard_background: Color,
}

impl GroupContent {
    pub fn is_artboard(&self) -> bool {
        self.artboard_bounds.is_some()
    }
}

/// What a layer holds, by kind.
#[derive(Clone, Debug)]
pub enum LayerContent {
    Raster(RasterContent),
    Group(GroupContent),
    Shape(ShapeContent),
    Text(TextContent),
    Fill(FillContent),
    Frame(FrameContent),
    SmartObject(SmartObjectContent),
    Adjustment(AdjustmentContent),
}

/// A layer of any kind (`Layer`).
#[derive(Clone, Debug)]
pub struct Layer {
    id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    /// Scales the layer content but not its layer style effects.
    pub fill_opacity: f32,
    pub blend_mode: LayerBlendMode,
    /// The layer is clipped to the nearest unclipped layer below it.
    pub is_clipped: bool,
    pub lock_transparency: bool,
    pub lock_pixels: bool,
    pub lock_position: bool,
    pub lock_all: bool,
    pub is_background: bool,
    /// Layers with the same non-zero link id move together.
    pub link_id: i32,
    /// The layer mask in document coordinates: 255 reveals, 0 hides.
    pub mask: Option<Mask>,
    pub mask_enabled: bool,
    pub style: Option<LayerStyle>,
    pub label_color: Option<Color>,
    pub content: LayerContent,
}

impl Layer {
    fn with_content(name: impl Into<String>, content: LayerContent) -> Self {
        Self {
            id: next_id(),
            name: name.into(),
            visible: true,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: LayerBlendMode::Normal,
            is_clipped: false,
            lock_transparency: false,
            lock_pixels: false,
            lock_position: false,
            lock_all: false,
            is_background: false,
            link_id: 0,
            mask: None,
            mask_enabled: true,
            style: None,
            label_color: None,
            content,
        }
    }

    /// A pixel layer (`new RasterLayer(name, surface, offset)`).
    pub fn raster(name: impl Into<String>, surface: Surface, offset: PointI) -> Self {
        Self::with_content(name, LayerContent::Raster(RasterContent { surface, offset }))
    }

    /// An empty, expanded group in Pass Through (`new GroupLayer(name)`).
    pub fn group(name: impl Into<String>) -> Self {
        let mut layer = Self::with_content(
            name,
            LayerContent::Group(GroupContent { children: Vec::new(), expanded: true, artboard_bounds: None, artboard_background: Color::WHITE }),
        );
        layer.blend_mode = LayerBlendMode::PassThrough;
        layer
    }

    /// A shape layer (`new ShapeLayer(name, path)`).
    pub fn shape(name: impl Into<String>, shape: ShapeContent) -> Self {
        Self::with_content(name, LayerContent::Shape(shape))
    }

    /// A text layer (`new TextLayer(name)` with its properties set).
    pub fn text(name: impl Into<String>, text: TextContent) -> Self {
        Self::with_content(name, LayerContent::Text(text))
    }

    /// A fill layer (`new FillLayer(name)`).
    pub fn fill(name: impl Into<String>, fill: FillContent) -> Self {
        Self::with_content(name, LayerContent::Fill(fill))
    }

    /// A frame layer (`new FrameLayer(name, frame, ellipse)`).
    pub fn frame(name: impl Into<String>, frame: FrameContent) -> Self {
        Self::with_content(name, LayerContent::Frame(frame))
    }

    /// A smart object (`new SmartObjectLayer(name, source)`).
    pub fn smart_object(name: impl Into<String>, smart: SmartObjectContent) -> Self {
        Self::with_content(name, LayerContent::SmartObject(smart))
    }

    /// An adjustment layer (`new AdjustmentLayer(name, settings)`).
    pub fn adjustment(name: impl Into<String>, settings: crate::adjustment::AdjustmentSettings) -> Self {
        Self::with_content(name, LayerContent::Adjustment(AdjustmentContent { settings }))
    }

    pub fn is_adjustment(&self) -> bool {
        matches!(self.content, LayerContent::Adjustment(_))
    }

    /// The style when it has any effect on.
    pub fn active_style(&self) -> Option<&LayerStyle> {
        self.style.as_ref().filter(|s| s.has_any())
    }

    pub fn id(&self) -> LayerId {
        self.id
    }

    pub fn as_shape(&self) -> Option<&ShapeContent> {
        match &self.content {
            LayerContent::Shape(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&TextContent> {
        match &self.content {
            LayerContent::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_text_mut(&mut self) -> Option<&mut TextContent> {
        match &mut self.content {
            LayerContent::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn kind(&self) -> LayerKind {
        match &self.content {
            LayerContent::Raster(_) => LayerKind::Raster,
            LayerContent::Group(_) => LayerKind::Group,
            LayerContent::Shape(_) => LayerKind::Shape,
            LayerContent::Text(_) => LayerKind::Text,
            LayerContent::Fill(_) => LayerKind::Fill,
            LayerContent::Frame(_) => LayerKind::Frame,
            LayerContent::SmartObject(_) => LayerKind::SmartObject,
            LayerContent::Adjustment(_) => LayerKind::Adjustment,
        }
    }

    pub fn as_raster(&self) -> Option<&RasterContent> {
        match &self.content {
            LayerContent::Raster(r) => Some(r),
            _ => None,
        }
    }

    pub fn as_raster_mut(&mut self) -> Option<&mut RasterContent> {
        match &mut self.content {
            LayerContent::Raster(r) => Some(r),
            _ => None,
        }
    }

    pub fn as_group(&self) -> Option<&GroupContent> {
        match &self.content {
            LayerContent::Group(g) => Some(g),
            _ => None,
        }
    }

    pub fn as_group_mut(&mut self) -> Option<&mut GroupContent> {
        match &mut self.content {
            LayerContent::Group(g) => Some(g),
            _ => None,
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self.content, LayerContent::Group(_))
    }

    pub fn is_raster(&self) -> bool {
        matches!(self.content, LayerContent::Raster(_))
    }

    /// Children, bottom to top; empty for layers that are not groups.
    pub fn children(&self) -> &[Layer] {
        match &self.content {
            LayerContent::Group(g) => &g.children,
            _ => &[],
        }
    }

    /// Makes the layer the locked Background layer, or a normal one with its place and transparency unlocked.
    pub(crate) fn set_background(&mut self, background: bool) {
        self.is_background = background;
        self.lock_position = background;
        self.lock_transparency = background;
    }

    pub fn can_edit_pixels(&self) -> bool {
        !self.lock_all && !self.lock_pixels
    }

    pub fn can_move(&self) -> bool {
        !self.lock_all && !self.lock_position
    }

    /// An independent copy with a new identity, no link and pixels of its own; a group's children are duplicated
    /// too (`Layer.Duplicate`).
    pub fn duplicate(&self) -> Layer {
        let mut copy = self.clone();
        copy.id = next_id();
        copy.link_id = 0;
        copy.detach_surfaces();
        copy
    }

    fn detach_surfaces(&mut self) {
        if let Some(mask) = &self.mask {
            self.mask = Some(mask.deep_clone());
        }
        match &mut self.content {
            LayerContent::Raster(r) => r.surface = r.surface.deep_clone(),
            LayerContent::Group(g) => {
                for child in &mut g.children {
                    *child = child.duplicate();
                }
            }
            LayerContent::Frame(f) => f.content = f.content.as_ref().map(Surface::deep_clone),
            LayerContent::SmartObject(s) => s.source = s.source.deep_clone(),
            // A copy's path is new objects in C#: new anchor and sub-path ids.
            LayerContent::Shape(s) => s.path.sub_paths = s.path.sub_paths.iter().map(crate::vector::SubPath::duplicate).collect(),
            LayerContent::Text(_) | LayerContent::Fill(_) | LayerContent::Adjustment(_) => {}
        }
    }

    /// Bounds of the visible content in document coordinates (`GetContentBounds`).
    pub fn content_bounds(&self) -> Rect {
        match &self.content {
            LayerContent::Raster(r) => r.surface_bounds().to_rect(),
            LayerContent::Group(g) => {
                if let Some(artboard) = g.artboard_bounds {
                    return artboard.to_rect();
                }
                let mut bounds = Rect::EMPTY;
                for child in g.children.iter().filter(|c| c.visible && !c.is_adjustment()) {
                    let child_bounds = child.content_bounds();
                    bounds = if bounds.is_empty() { child_bounds } else { Rect::union(bounds, child_bounds) };
                }
                bounds
            }
            LayerContent::Shape(s) => s.content_bounds(),
            LayerContent::Text(t) => t.content_bounds(),
            LayerContent::Frame(f) => f.frame,
            LayerContent::SmartObject(s) => s.content_bounds(),
            LayerContent::Fill(_) | LayerContent::Adjustment(_) => Rect::EMPTY,
        }
    }

    /// A writable mask, created revealing everything when there is none and copied first when it is shared with
    /// history (`GetWritableMask`).
    pub fn writable_mask(&mut self, width: i32, height: i32) -> &mut crate::surface::MaskData {
        self.mask.get_or_insert_with(|| Mask::new(width, height, 255)).make_mut()
    }

    /// Offsets the content (`Translate`): a raster layer moves by whole pixels, rounded half to even.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.content {
            LayerContent::Raster(r) => r.offset = PointI::new(r.offset.x + round_i(dx), r.offset.y + round_i(dy)),
            LayerContent::Group(g) => {
                for child in &mut g.children {
                    child.translate(dx, dy);
                }
                if let Some(bounds) = &mut g.artboard_bounds {
                    bounds.offset(round_i(dx), round_i(dy));
                }
            }
            LayerContent::Shape(s) => s.path.offset(crate::geometry::Point::new(dx, dy)),
            LayerContent::Text(t) => t.translate(dx, dy),
            LayerContent::Frame(f) => f.translate(dx, dy),
            LayerContent::SmartObject(s) => s.translate(dx, dy),
            LayerContent::Fill(_) | LayerContent::Adjustment(_) => {}
        }
    }

    /// The surfaces and masks this layer and its descendants hold, for the history's memory estimate.
    pub(crate) fn for_each_surface(&self, f: &mut dyn FnMut(usize, u64)) {
        if let Some(mask) = &self.mask {
            f(mask.addr(), mask.byte_size());
        }
        match &self.content {
            LayerContent::Raster(r) => f(r.surface.addr(), r.surface.byte_size()),
            LayerContent::Group(g) => {
                for child in &g.children {
                    child.for_each_surface(f);
                }
            }
            LayerContent::Frame(FrameContent { content: Some(c), .. }) => f(c.addr(), c.byte_size()),
            LayerContent::SmartObject(s) => f(s.source.addr(), s.source.byte_size()),
            _ => {}
        }
    }

    /// The pixels (width times height) of the surfaces and masks this layer and its descendants hold:
    /// `Surfaces.Sum(s => s.Width * s.Height)`, which decides whether a whole-document edit runs in the background.
    pub fn surface_pixels(&self) -> u64 {
        let area = |w: i32, h: i32| w.max(0) as u64 * h.max(0) as u64;
        let own = self.mask.as_ref().map_or(0, |m| area(m.width(), m.height()));
        own + match &self.content {
            LayerContent::Raster(r) => area(r.surface.width(), r.surface.height()),
            LayerContent::Group(g) => g.children.iter().map(Layer::surface_pixels).sum(),
            LayerContent::Frame(FrameContent { content: Some(c), .. }) => area(c.width(), c.height()),
            LayerContent::SmartObject(s) => area(s.source.width(), s.source.height()),
            _ => 0,
        }
    }

    /// This layer's descendants, depth first, each before its own children (`GroupLayer.Descendants`).
    pub fn descendants(&self) -> Vec<&Layer> {
        let mut out = Vec::new();
        fn walk<'a>(layer: &'a Layer, out: &mut Vec<&'a Layer>) {
            for child in layer.children() {
                out.push(child);
                walk(child, out);
            }
        }
        walk(self, &mut out);
        out
    }

    pub(crate) fn find(&self, id: LayerId) -> Option<&Layer> {
        for child in self.children() {
            if child.id == id {
                return Some(child);
            }
            if let Some(found) = child.find(id) {
                return Some(found);
            }
        }
        None
    }

    pub(crate) fn find_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        let LayerContent::Group(g) = &mut self.content else { return None };
        for child in &mut g.children {
            if child.id == id {
                return Some(child);
            }
            if let Some(found) = child.find_mut(id) {
                return Some(found);
            }
        }
        None
    }

    /// The id of the group holding `id` and its index there, searching below this layer.
    pub(crate) fn locate(&self, id: LayerId) -> Option<(LayerId, usize)> {
        for (i, child) in self.children().iter().enumerate() {
            if child.id == id {
                return Some((self.id, i));
            }
            if let Some(found) = child.locate(id) {
                return Some(found);
            }
        }
        None
    }
}
