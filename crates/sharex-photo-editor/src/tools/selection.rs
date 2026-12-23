//! What the selection tools share (`Tools/SelectionToolBase.cs`), and the marquee tools (`Tools/MarqueeTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;
use tiny_skia::{Path, PathBuilder};

use super::{EditorCommand, EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, dotnet_fixed, drag_rect, format_args, push_history};
use crate::geometry::{Point, Rect, RectI};
use crate::imaging::{SelectionMode, mask_ops};
use crate::surface::Mask;
use crate::vector::FillType;

/// The selection mode buttons' icons and tooltips, in their order (`OptionsBuilder.SelectionMode`).
pub const SELECTION_MODES: [(SelectionMode, &str); 4] = [
    (SelectionMode::Replace, "photo-editor/selection-new"),
    (SelectionMode::Add, "photo-editor/selection-add"),
    (SelectionMode::Subtract, "photo-editor/selection-subtract"),
    (SelectionMode::Intersect, "photo-editor/selection-intersect"),
];

/// The tooltip of a selection mode button.
pub fn selection_mode_tip(mode: SelectionMode) -> &'static str {
    tr(match mode {
        SelectionMode::Replace => s::OptionsBuilder_NewSelectionTip,
        SelectionMode::Add => s::OptionsBuilder_AddToSelectionTip,
        SelectionMode::Subtract => s::OptionsBuilder_SubtractFromSelectionTip,
        SelectionMode::Intersect => s::OptionsBuilder_IntersectWithSelectionTip,
    })
}

/// A polygon path (`SKPath.AddPoly`, closed).
pub(crate) fn poly(points: &[Point]) -> Option<Path> {
    let mut b = PathBuilder::new();
    b.move_to(points[0].x, points[0].y);
    for p in &points[1..] {
        b.line_to(p.x, p.y);
    }
    b.close();
    b.finish()
}

/// `SelectionToolBase`: the mode, feather and antialiasing, and dragging the selection outline.
pub struct SelectionBase {
    pub mode: SelectionMode,
    pub feather: f32,
    pub anti_alias: bool,
    move_start: Point,
    move_original: Option<Mask>,
}

impl Default for SelectionBase {
    fn default() -> Self {
        Self { mode: SelectionMode::Replace, feather: 0.0, anti_alias: true, move_start: Point::default(), move_original: None }
    }
}

impl SelectionBase {
    pub fn with_mode(mode: SelectionMode) -> Self {
        Self { mode, ..Self::default() }
    }

    pub fn is_moving_selection(&self) -> bool {
        self.move_original.is_some()
    }

    /// `ResolveMode`: Shift adds, Alt subtracts, both intersect; else the options bar's mode.
    pub fn resolve_mode(&self, input: &ToolInput) -> SelectionMode {
        match (input.shift(), input.alt()) {
            (true, true) => SelectionMode::Intersect,
            (true, false) => SelectionMode::Add,
            (false, true) => SelectionMode::Subtract,
            _ => self.mode,
        }
    }

    /// `TryBeginMove`: a press inside the selection in replace mode drags its outline.
    pub fn try_begin_move(&mut self, host: &dyn EditorHost, input: &ToolInput) -> bool {
        let Some(doc) = host.document() else { return false };
        let Some(selection) = doc.selection() else { return false };
        if self.resolve_mode(input) != SelectionMode::Replace {
            return false;
        }
        let p = input.doc_pixel();
        if doc.selection_at(p.x, p.y) < 0.5 {
            return false;
        }
        self.move_start = input.doc;
        self.move_original = Some(selection.clone());
        true
    }

    pub fn update_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(original) = &self.move_original else { return };
        let Some(doc) = host.document_mut() else { return };
        let (dx, dy) = ((input.doc.x - self.move_start.x).round_ties_even(), (input.doc.y - self.move_start.y).round_ties_even());
        let moved = mask_ops::translate(original, dx as i32, dy as i32, doc.width(), doc.height());
        doc.set_selection(Some(moved));
        host.invalidate_overlay();
    }

    pub fn end_move(&mut self, host: &mut dyn EditorHost) {
        let Some(original) = self.move_original.take() else { return };
        // A click without a move changed nothing.
        if host.document().and_then(|d| d.selection()).is_some_and(|s| s.data() == original.data()) {
            return;
        }
        push_history(host, tr(s::SelectionToolBase_MoveSelection));
    }

    /// `ApplySelection`: feathers the shape, combines it with the selection, and records it.
    pub fn apply_selection(&self, host: &mut dyn EditorHost, mut shape: Mask, mode: SelectionMode, history: &str) {
        let Some(doc) = host.document_mut() else { return };
        if self.feather > 0.0 {
            mask_ops::blur(shape.make_mut(), self.feather);
        }
        let result = mask_ops::combine(doc.selection(), &shape, mode);
        doc.set_selection(result);
        push_history(host, history);
        host.invalidate_canvas(None);
    }

    /// `ApplyPath`: a path filled into a document-sized mask (winding), then [`Self::apply_selection`].
    pub fn apply_path(&self, host: &mut dyn EditorHost, path: Option<&Path>, mode: SelectionMode, history: &str, anti_alias: bool) {
        let Some(doc) = host.document() else { return };
        let mask = mask_ops::from_path(path, FillType::Winding, doc.width(), doc.height(), anti_alias);
        self.apply_selection(host, mask, mode, history);
    }

    /// `BuildCommonOptions`: the mode buttons, then feather and antialiasing when the tool has them.
    pub fn common_options(&self, feather: bool, anti_alias: bool) -> Vec<ToolOption> {
        let mut options = vec![ToolOption::SelectionMode { id: "mode", value: self.mode }, ToolOption::Separator];
        if feather {
            options.push(
                ToolOption::number("feather", tr(s::EditorCommands_FeatherColon).into(), 0.0, 1000.0, self.feather as f64, "0.#", Some("px".into()))
                    .with_increment(0.5),
            );
        }
        if anti_alias {
            options.push(ToolOption::check("antialias", s::Tools_AntiAlias, self.anti_alias));
        }
        options
    }

    /// The common options' changes; true when `id` was one of them.
    pub fn set_common_option(&mut self, id: &str, value: &OptionValue) -> bool {
        match (id, value) {
            ("mode", OptionValue::Selection(m)) => self.mode = *m,
            ("feather", OptionValue::Number(v)) => self.feather = *v as f32,
            ("antialias", OptionValue::Bool(v)) => self.anti_alias = *v,
            _ => return false,
        }
        true
    }

    /// `DeselectOnClick`: a click without a drag deselects, in replace mode.
    pub fn deselect_on_click(&self, host: &mut dyn EditorHost, mode: SelectionMode) {
        let Some(doc) = host.document_mut() else { return };
        if doc.selection().is_some() && mode == SelectionMode::Replace {
            doc.set_selection(None);
            push_history(host, tr(s::EditorCommands_Deselect));
            host.invalidate_canvas(None);
        }
    }
}

/// The Select and Mask button most selection tools end their bar with.
pub(crate) fn select_and_mask_button(tooltip: Option<String>) -> ToolOption {
    ToolOption::Button { id: "selectandmask", text: tr(s::EditorCommands_SelectAndMaskEllipsis).into(), tooltip }
}

pub(crate) fn select_subject_button() -> ToolOption {
    ToolOption::button("selectsubject", tr(s::EditorCommands_SelectSubject))
}

/// Runs the Select Subject and Select and Mask buttons; true when `id` was one of them.
pub(crate) fn run_select_buttons(host: &mut dyn EditorHost, id: &str) -> bool {
    match id {
        "selectandmask" => host.run_command(EditorCommand::SelectAndMask),
        "selectsubject" => host.run_command(EditorCommand::SelectSubject),
        _ => return false,
    }
    true
}

/// The marquee styles (`MarqueeStyle`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarqueeStyle {
    #[default]
    Normal,
    FixedRatio,
    FixedSize,
}

impl MarqueeStyle {
    pub const ALL: [MarqueeStyle; 3] = [MarqueeStyle::Normal, MarqueeStyle::FixedRatio, MarqueeStyle::FixedSize];

    pub fn name(self) -> &'static str {
        tr(match self {
            MarqueeStyle::Normal => s::Enum_MarqueeStyle_Normal,
            MarqueeStyle::FixedRatio => s::Enum_MarqueeStyle_FixedRatio,
            MarqueeStyle::FixedSize => s::Enum_MarqueeStyle_FixedSize,
        })
    }
}

/// `MathF.Sign`.
fn sign(v: f32) -> f32 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// The Rectangular and Elliptical Marquee tools (`MarqueeTool`).
pub struct MarqueeTool {
    ellipse: bool,
    pub base: SelectionBase,
    start: Point,
    current: Point,
    dragging: bool,
    mode: SelectionMode,
    square: bool,
    from_center: bool,
    pub style: MarqueeStyle,
    pub fixed_width: f32,
    pub fixed_height: f32,
}

impl MarqueeTool {
    pub fn new(ellipse: bool) -> Self {
        Self {
            ellipse,
            base: SelectionBase::default(),
            start: Point::default(),
            current: Point::default(),
            dragging: false,
            mode: SelectionMode::Replace,
            square: false,
            from_center: false,
            style: MarqueeStyle::Normal,
            fixed_width: 64.0,
            fixed_height: 64.0,
        }
    }

    fn rect(&self) -> Rect {
        if self.style == MarqueeStyle::FixedSize {
            let (w, h) = (self.fixed_width, self.fixed_height);
            return if self.from_center {
                Rect::from_xywh(self.current.x - w / 2.0, self.current.y - h / 2.0, w, h)
            } else {
                Rect::from_xywh(self.current.x, self.current.y, w, h)
            };
        }
        let mut end = self.current;
        if self.style == MarqueeStyle::FixedRatio && self.fixed_height > 0.0 {
            let ratio = self.fixed_width / self.fixed_height;
            let (dx, dy) = (end.x - self.start.x, end.y - self.start.y);
            // `MathF.Max`: NaN wins.
            let h = crate::imaging::color_math::max_nan(dy.abs(), dx.abs() / ratio);
            end = Point::new(self.start.x + sign(if dx == 0.0 { 1.0 } else { dx }) * h * ratio, self.start.y + sign(if dy == 0.0 { 1.0 } else { dy }) * h);
            return drag_rect(self.start, end, false, self.from_center);
        }
        let r = drag_rect(self.start, end, self.square, self.from_center);
        if self.ellipse { r } else { Rect::new(r.left.round_ties_even(), r.top.round_ties_even(), r.right.round_ties_even(), r.bottom.round_ties_even()) }
    }
}

impl Tool for MarqueeTool {
    fn id(&self) -> ToolId {
        if self.ellipse { ToolId::EllipticalMarquee } else { ToolId::RectangularMarquee }
    }
    fn name(&self) -> &'static str {
        tr(if self.ellipse { s::MarqueeTools_EllipticalMarqueeTool } else { s::MarqueeTools_RectangularMarqueeTool })
    }
    fn hint(&self) -> &'static str {
        tr(s::MarqueeTools_Hint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        if self.base.try_begin_move(host, input) {
            return;
        }
        self.mode = self.base.resolve_mode(input);
        self.start = input.doc;
        self.current = input.doc;
        self.dragging = true;
        if self.style == MarqueeStyle::FixedSize {
            self.current = Point::new(self.start.x + self.fixed_width, self.start.y + self.fixed_height);
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.base.is_moving_selection() {
            self.base.update_move(host, input);
            return;
        }
        if !self.dragging {
            return;
        }
        self.square = (input.shift() && self.mode != SelectionMode::Add) || self.style == MarqueeStyle::FixedRatio;
        self.from_center = input.alt() && self.mode != SelectionMode::Subtract;
        self.current = input.doc;
        host.invalidate_overlay();
        let r = self.rect();
        host.set_status(Some(format_args(tr(s::Tools_SizeInfo), &[&dotnet_fixed(r.width(), 0), &dotnet_fixed(r.height(), 0)])));
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.base.is_moving_selection() {
            self.base.end_move(host);
            return;
        }
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        let r = self.rect();
        host.invalidate_overlay();
        if r.width() < 1.0 || r.height() < 1.0 {
            self.base.deselect_on_click(host, self.mode);
            return;
        }
        let path = tiny_skia::Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
            .and_then(|r| if self.ellipse { PathBuilder::from_oval(r) } else { Some(PathBuilder::from_rect(r)) });
        // The rectangle is never antialiased.
        let anti_alias = self.ellipse && self.base.anti_alias;
        let history = tr(if self.ellipse { s::MarqueeTools_EllipticalMarquee } else { s::MarqueeTools_RectangularMarquee });
        self.base.apply_path(host, path.as_ref(), self.mode, history, anti_alias);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging {
            return;
        }
        let r = self.rect();
        if self.ellipse { overlay.ellipse(r, OverlayPen::Light) } else { overlay.rect(r, OverlayPen::Light) }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = self.base.common_options(true, self.ellipse);
        let fixed = self.style != MarqueeStyle::Normal;
        let size = |id, label, value: f32| {
            ToolOption::number(id, tr(label).into(), 1.0, 30000.0, value as f64, "0", None).with_width(64.0).with_enabled(fixed)
        };
        options.extend([
            ToolOption::Separator,
            ToolOption::Combo {
                id: "style",
                label: Some(tr(s::MarqueeTools_StyleColon).into()),
                items: MarqueeStyle::ALL.iter().map(|m| m.name().to_string()).collect(),
                selected: MarqueeStyle::ALL.iter().position(|&m| m == self.style).unwrap(),
                width: 110.0,
                tooltip: None,
            },
            size("width", s::CropTools_WColon, self.fixed_width),
            size("height", s::CropTools_HColon, self.fixed_height),
            ToolOption::Separator,
            select_and_mask_button(Some(tr(s::MarqueeTools_RefineEdgeTip).into())),
        ]);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if self.base.set_common_option(id, &value) || run_select_buttons(host, id) {
            return;
        }
        match (id, value) {
            ("style", OptionValue::Index(i)) if i < 3 => {
                self.style = MarqueeStyle::ALL[i];
                host.refresh_options();
            }
            ("width", OptionValue::Number(v)) => self.fixed_width = v as f32,
            ("height", OptionValue::Number(v)) => self.fixed_height = v as f32,
            _ => {}
        }
    }

}

/// The Single Row and Single Column Marquee tools (`SingleLineMarqueeTool`): a one-pixel line across the document.
pub struct SingleLineMarqueeTool {
    row: bool,
    pub base: SelectionBase,
    hover: Option<Point>,
}

impl SingleLineMarqueeTool {
    pub fn new(row: bool) -> Self {
        Self { row, base: SelectionBase::default(), hover: None }
    }
}

impl Tool for SingleLineMarqueeTool {
    fn id(&self) -> ToolId {
        if self.row { ToolId::SingleRowMarquee } else { ToolId::SingleColumnMarquee }
    }
    fn name(&self) -> &'static str {
        tr(if self.row { s::MarqueeTools_SingleRowMarqueeTool } else { s::MarqueeTools_SingleColumnMarqueeTool })
    }
    fn hint(&self) -> &'static str {
        tr(if self.row { s::MarqueeTools_SingleRowHint } else { s::MarqueeTools_SingleColumnHint })
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        let p = input.doc_pixel();
        let (w, h) = (doc.width(), doc.height());
        let rect = if self.row { RectI::new(0, p.y, w, p.y + 1) } else { RectI::new(p.x, 0, p.x + 1, h) };
        // `Name.Replace(" Tool", "")`.
        let history = self.name().replace(" Tool", "");
        self.base.apply_selection(host, mask_ops::from_rect(rect, w, h), self.base.resolve_mode(input), &history);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = Some(input.doc);
        host.invalidate_overlay();
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let (Some(p), Some(doc)) = (self.hover, host.document()) else { return };
        let (w, h) = (doc.width() as f32, doc.height() as f32);
        if self.row {
            let y = p.y.floor() + 0.5;
            overlay.line(Point::new(0.0, y), Point::new(w, y), OverlayPen::Light);
        } else {
            let x = p.x.floor() + 0.5;
            overlay.line(Point::new(x, 0.0), Point::new(x, h), OverlayPen::Light);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        self.base.common_options(false, false)
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        self.base.set_common_option(id, &value);
    }

}
