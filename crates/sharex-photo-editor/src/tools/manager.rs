//! The tool set (`ToolManager.cs`, `ToolRegistry.cs`): every tool, the toolbar's groups, the active tool and the
//! one-letter shortcuts.

use std::collections::{BTreeMap, HashSet};

use super::{EditorHost, Key, Modifiers, Tool, ToolId, ToolRequest, TransformMode, TransformTool};
use crate::geometry::{Matrix, Rect};
use super::{
    AdjustmentBrushKind, ArtHistoryBrushTool, BackgroundEraserTool, BlurKind, BrushKindBrush, ColorReplacementTool, DodgeBurnTool, EraserTool,
    CloneStampKind, ContentAwareMoveTool, HealingBrushTool, HistoryBrushKind, MixerKind, PatchTool, PatternStampKind, RedEyeTool, SpotHealingTool, Painting, PencilTool, SharpenKind, SmudgeTool, SpongeTool,
    ColorSamplerTool, CountTool, EyedropperTool, GradientTool, HandTool, MagicEraserTool, PaintBucketTool, LassoTool, MagicWandTool, MagneticLassoTool, MarqueeTool, NoteTool, ObjectSelectionTool,
    PolygonalLassoTool, QuickSelectionTool, RotateViewTool, SelectionBrushTool, SingleLineMarqueeTool, ZoomTool, ArtboardTool, CropTool,
    FrameTool, MoveTool, PerspectiveCropTool, PenTool, FreeformPenTool, CurvaturePenTool, AnchorPointTool, PathSelectionTool, DirectSelectionTool, ShapeKind, ShapeTool, RulerTool, SliceSelectTool, SliceTool, TypeTool,
};

/// A toolbar slot: one or more tools sharing a flyout (`ToolGroup`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolGroup {
    pub name: String,
    pub tools: Vec<ToolId>,
    /// The tool the slot shows.
    pub current: ToolId,
}

impl ToolGroup {
    fn new(name: String, tools: Vec<ToolId>) -> Self {
        let current = tools[0];
        Self { name, tools, current }
    }
}

/// The toolbar's default groups (`ToolRegistry.DefaultLayout`), by their C# names.
pub fn default_layout() -> Vec<(&'static str, Vec<ToolId>)> {
    use ToolId::*;
    vec![
        ("Move", vec![Move, Artboard]),
        ("Marquee", vec![RectangularMarquee, EllipticalMarquee, SingleRowMarquee, SingleColumnMarquee]),
        ("Lasso", vec![Lasso, PolygonalLasso, MagneticLasso]),
        ("Object Selection", vec![ObjectSelection, QuickSelection, MagicWand, SelectionBrush]),
        ("Crop", vec![Crop, PerspectiveCrop, Slice, SliceSelect]),
        ("Frame", vec![Frame]),
        ("Eyedropper", vec![Eyedropper, ColorSampler, Ruler, Note, Count]),
        ("Healing", vec![SpotHealingBrush, Remove, HealingBrush, Patch, ContentAwareMove, RedEye]),
        ("Brush", vec![Brush, Pencil, ColorReplacement, MixerBrush, AdjustmentBrush]),
        ("Stamp", vec![CloneStamp, PatternStamp]),
        ("History Brush", vec![HistoryBrush, ArtHistoryBrush]),
        ("Eraser", vec![Eraser, BackgroundEraser, MagicEraser]),
        ("Gradient", vec![Gradient, PaintBucket]),
        ("Blur", vec![Blur, Sharpen, Smudge]),
        ("Dodge", vec![Dodge, Burn, Sponge]),
        ("Pen", vec![Pen, FreeformPen, CurvaturePen, AddAnchorPoint, DeleteAnchorPoint, ConvertPoint]),
        ("Type", vec![HorizontalType, VerticalType, VerticalTypeMask, HorizontalTypeMask]),
        ("Path Selection", vec![PathSelection, DirectSelection]),
        ("Shape", vec![Rectangle, Ellipse, Triangle, Polygon, Line, CustomShape]),
        ("Hand", vec![Hand, RotateView]),
        ("Zoom", vec![Zoom]),
    ]
}

/// A tool's one-letter shortcut (`ToolRegistry.Shortcuts`).
pub fn shortcut(id: ToolId) -> Option<char> {
    use ToolId::*;
    Some(match id {
        Move | Artboard => 'V',
        RectangularMarquee | EllipticalMarquee => 'M',
        Lasso | PolygonalLasso | MagneticLasso => 'L',
        ObjectSelection | QuickSelection | MagicWand => 'W',
        Crop | PerspectiveCrop | Slice | SliceSelect => 'C',
        Frame => 'K',
        Eyedropper | ColorSampler | Ruler | Note | Count => 'I',
        SpotHealingBrush | Remove | HealingBrush | Patch | ContentAwareMove | RedEye => 'J',
        Brush | Pencil | ColorReplacement | MixerBrush | AdjustmentBrush => 'B',
        CloneStamp | PatternStamp => 'S',
        HistoryBrush | ArtHistoryBrush => 'Y',
        Eraser | BackgroundEraser | MagicEraser => 'E',
        Gradient | PaintBucket => 'G',
        Dodge | Burn | Sponge => 'O',
        Pen | FreeformPen | CurvaturePen => 'P',
        HorizontalType | VerticalType | VerticalTypeMask | HorizontalTypeMask => 'T',
        PathSelection | DirectSelection => 'A',
        Rectangle | Ellipse | Triangle | Polygon | Line | CustomShape => 'U',
        Hand => 'H',
        RotateView => 'R',
        Zoom => 'Z',
        _ => return None,
    })
}

/// Every tool (`ToolRegistry.CreateAll`).
fn create_all(host: &dyn EditorHost) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(MarqueeTool::new(false)),
        Box::new(MarqueeTool::new(true)),
        Box::new(SingleLineMarqueeTool::new(true)),
        Box::new(SingleLineMarqueeTool::new(false)),
        Box::new(LassoTool::default()),
        Box::new(PolygonalLassoTool::default()),
        Box::new(MagneticLassoTool::default()),
        Box::new(ObjectSelectionTool::default()),
        Box::new(QuickSelectionTool::default()),
        Box::new(MagicWandTool::default()),
        Box::new(SelectionBrushTool::default()),
        Box::new(Painting::new(BrushKindBrush)),
        Box::new(PencilTool::pencil()),
        Box::new(ColorReplacementTool::color_replacement()),
        Box::new(Painting::new(MixerKind::default())),
        Box::new(Painting::new(AdjustmentBrushKind::default())),
        Box::new(Painting::new(HistoryBrushKind)),
        Box::new(ArtHistoryBrushTool::art_history_brush()),
        Box::new(EraserTool::eraser()),
        Box::new(BackgroundEraserTool::background_eraser()),
        Box::new(Painting::new(BlurKind::default())),
        Box::new(Painting::new(SharpenKind::default())),
        Box::new(SmudgeTool::smudge()),
        Box::new(DodgeBurnTool::dodge_burn(true)),
        Box::new(DodgeBurnTool::dodge_burn(false)),
        Box::new(SpongeTool::sponge()),
        Box::new(Painting::new(CloneStampKind::default())),
        Box::new(Painting::new(PatternStampKind::default())),
        Box::new(HealingBrushTool::healing_brush()),
        Box::new(SpotHealingTool::spot_healing(false)),
        Box::new(SpotHealingTool::spot_healing(true)),
        Box::new(PatchTool::default()),
        Box::new(ContentAwareMoveTool::default()),
        Box::new(RedEyeTool::default()),
        Box::new(CropTool::default()),
        Box::new(PerspectiveCropTool::default()),
        Box::new(SliceTool::default()),
        Box::new(SliceSelectTool::default()),
        Box::new(FrameTool::default()),
        Box::new(RulerTool::default()),
        Box::new(ArtboardTool::default()),
        Box::new(MoveTool::default()),
        Box::new(PenTool::default()),
        Box::new(FreeformPenTool::default()),
        Box::new(CurvaturePenTool::default()),
        Box::new(AnchorPointTool::new(ToolId::AddAnchorPoint)),
        Box::new(AnchorPointTool::new(ToolId::DeleteAnchorPoint)),
        Box::new(AnchorPointTool::new(ToolId::ConvertPoint)),
        Box::new(PathSelectionTool::default()),
        Box::new(DirectSelectionTool::default()),
        Box::new(ShapeTool::new(ShapeKind::Rectangle)),
        Box::new(ShapeTool::new(ShapeKind::Ellipse)),
        Box::new(ShapeTool::new(ShapeKind::Triangle)),
        Box::new(ShapeTool::new(ShapeKind::Polygon)),
        Box::new(ShapeTool::new(ShapeKind::Line)),
        Box::new(ShapeTool::new(ShapeKind::Custom)),
        Box::new(TypeTool::new(false, false)),
        Box::new(TypeTool::new(true, false)),
        Box::new(TypeTool::new(true, true)),
        Box::new(TypeTool::new(false, true)),
        Box::new(TransformTool::default()),
        Box::new(EyedropperTool::default()),
        Box::new(GradientTool::default()),
        Box::new(PaintBucketTool::default()),
        Box::new(MagicEraserTool::default()),
        Box::new(ColorSamplerTool::default()),
        Box::new(NoteTool::new(host.user_name())),
        Box::new(CountTool::default()),
        Box::new(HandTool::default()),
        Box::new(RotateViewTool::default()),
        Box::new(ZoomTool::default()),
    ]
}

/// Owns every tool, the toolbar's groups and the shortcuts (`ToolManager`).
pub struct ToolManager {
    tools: BTreeMap<ToolId, Box<dyn Tool>>,
    default_groups: Vec<ToolGroup>,
    groups: Vec<ToolGroup>,
    active: ToolId,
    previous: Option<ToolId>,
}

impl ToolManager {
    pub fn new(host: &dyn EditorHost) -> Self {
        Self::with_tools(create_all(host))
    }

    /// A manager over these tools. The default groups keep only the tools given, so a group with none of them is
    /// left out. The Move tool is active, or the first tool of the layout when the list has no Move tool.
    pub fn with_tools(list: Vec<Box<dyn Tool>>) -> Self {
        let tools: BTreeMap<ToolId, Box<dyn Tool>> = list.into_iter().map(|t| (t.id(), t)).collect();
        let default_groups: Vec<ToolGroup> = default_layout()
            .into_iter()
            .filter_map(|(name, ids)| {
                let ids: Vec<ToolId> = ids.into_iter().filter(|id| tools.contains_key(id)).collect();
                (!ids.is_empty()).then(|| ToolGroup::new(name.to_string(), ids))
            })
            .collect();
        let active = if tools.contains_key(&ToolId::Move) {
            ToolId::Move
        } else {
            default_groups.first().map(|g| g.tools[0]).or_else(|| tools.keys().next().copied()).expect("at least one tool")
        };
        Self { tools, groups: default_groups.clone(), default_groups, active, previous: None }
    }

    pub fn default_groups(&self) -> &[ToolGroup] {
        &self.default_groups
    }

    pub fn groups(&self) -> &[ToolGroup] {
        &self.groups
    }

    pub fn active_id(&self) -> ToolId {
        self.active
    }

    pub fn active(&self) -> &dyn Tool {
        self.tools[&self.active].as_ref()
    }

    pub fn active_mut(&mut self) -> &mut dyn Tool {
        self.tools.get_mut(&self.active).unwrap().as_mut()
    }

    /// The tool to return to after a spring-loaded tool is let go (`Previous`).
    pub fn previous(&self) -> Option<ToolId> {
        self.previous
    }

    pub fn all(&self) -> impl Iterator<Item = &dyn Tool> {
        self.tools.values().map(|t| t.as_ref())
    }

    pub fn get(&self, id: ToolId) -> Option<&dyn Tool> {
        self.tools.get(&id).map(|t| t.as_ref())
    }

    pub fn get_mut(&mut self, id: ToolId) -> Option<&mut dyn Tool> {
        self.tools.get_mut(&id).map(|t| t.as_mut())
    }

    /// The tool of a type (`Get<T>`).
    pub fn get_as<T: Tool>(&self) -> Option<&T> {
        self.tools.values().find_map(|t| t.as_any().downcast_ref::<T>())
    }

    pub fn get_as_mut<T: Tool>(&mut self) -> Option<&mut T> {
        self.tools.values_mut().find_map(|t| t.as_any_mut().downcast_mut::<T>())
    }

    pub fn find_group(&self, id: ToolId) -> Option<usize> {
        self.groups.iter().position(|g| g.tools.contains(&id))
    }

    /// Makes a tool active (`Select`): the old one is deactivated first. True when the active tool changed (the
    /// C# `ActiveChanged` event).
    pub fn select(&mut self, host: &mut dyn EditorHost, id: ToolId) -> bool {
        if id == self.active || !self.tools.contains_key(&id) {
            return false;
        }
        let old = self.active;
        self.active_mut().deactivate(host);
        // A tool can select another while it deactivates (Free Transform commits and goes back to its tool): as in
        // C#, that select runs first, inside this one.
        self.run_requests(host, old);
        self.previous = Some(self.active);
        self.active = id;
        if let Some(g) = self.find_group(id) {
            self.groups[g].current = id;
        }
        self.active_mut().activate(host);
        true
    }

    /// Carries out what a tool asked for while handling an event ([`Tool::take_request`]).
    fn run_requests(&mut self, host: &mut dyn EditorHost, tool: ToolId) {
        while let Some(request) = self.tools.get_mut(&tool).and_then(|t| t.take_request()) {
            match request {
                ToolRequest::Select(id) => {
                    self.select(host, id);
                }
            }
        }
    }

    /// Runs `f` on a tool, then whatever the tool asked for. The window sends events through the manager's methods,
    /// which use this; a test harness that drives one tool directly uses it too.
    pub fn with_tool<R>(&mut self, host: &mut dyn EditorHost, tool: ToolId, f: impl FnOnce(&mut dyn Tool, &mut dyn EditorHost) -> R) -> Option<R> {
        let t = self.tools.get_mut(&tool)?;
        let result = f(t.as_mut(), host);
        self.run_requests(host, tool);
        Some(result)
    }

    /// Starts Free Transform on the active layer or selection (`TransformTool.Begin`: Edit > Free Transform and the
    /// Edit > Transform commands): makes it active, remembering the tool to go back to. False when nothing can be
    /// transformed (the tool has said why).
    pub fn begin_transform(&mut self, host: &mut dyn EditorHost, mode: TransformMode, history_name: Option<String>) -> bool {
        // A transform still open is applied first: the new one would frame its preview, and would forget the layer its
        // floating pixels go back to.
        self.commit_transform(host);
        let active = self.active;
        let Some(transform) = self.get_as_mut::<TransformTool>() else { return false };
        let began = transform.begin(host, mode, history_name);
        self.run_requests(host, ToolId::FreeTransform);
        if !began {
            return false;
        }
        let transform = self.get_as_mut::<TransformTool>().unwrap();
        if active != ToolId::FreeTransform {
            transform.return_to = Some(active);
        }
        self.select(host, ToolId::FreeTransform);
        host.refresh_options();
        host.invalidate_overlay();
        true
    }

    /// `TransformTool.Abandon`: drops a Free Transform session whose layer an undo or redo replaced, without changing
    /// the document, and goes back to the tool it came from. The window calls it after each undo and redo, as C#'s
    /// does.
    pub fn abandon_transform(&mut self, host: &mut dyn EditorHost) {
        self.with_tool(host, ToolId::FreeTransform, |t, h| {
            if let Some(transform) = t.as_any_mut().downcast_mut::<TransformTool>() {
                transform.abandon(h);
            }
        });
    }

    /// `TransformTool.ApplyImmediate`: a matrix over the layer's (or selection's) bounds applied at once and recorded
    /// as `history_name` (rotate 90, flip and the other Edit > Transform commands).
    pub fn apply_transform(&mut self, host: &mut dyn EditorHost, matrix_for_bounds: &dyn Fn(Rect) -> Matrix, history_name: &str) {
        if !self.begin_transform(host, TransformMode::Free, Some(history_name.to_string())) {
            return;
        }
        self.with_tool(host, ToolId::FreeTransform, |t, h| {
            let transform = t.as_any_mut().downcast_mut::<TransformTool>().unwrap();
            transform.set_quad_from(matrix_for_bounds);
            transform.commit(h);
        });
    }

    /// Applies a Free Transform still open, if there is one: a command would work on its preview, which the transform
    /// then puts another one over.
    pub fn commit_transform(&mut self, host: &mut dyn EditorHost) {
        if self.get_as::<TransformTool>().is_some_and(TransformTool::is_active) {
            self.with_tool(host, ToolId::FreeTransform, |t, h| t.commit(h));
        }
    }

    /// Applies a customised toolbar (`ApplyLayout`): each saved group's tool names, and the tools hidden through
    /// Edit Toolbar. Tools a saved layout misses (after an update, say) go to their default group.
    pub fn apply_layout(&mut self, toolbar: &[Vec<String>], hidden: &[String]) {
        if toolbar.is_empty() && hidden.is_empty() {
            self.groups = self.default_groups.iter().map(|g| ToolGroup::new(g.name.clone(), g.tools.clone())).collect();
            return;
        }
        let is_hidden = |id: ToolId| hidden.iter().any(|h| *h == id.name());
        let layout: Vec<Vec<String>> = if toolbar.is_empty() {
            self.default_groups.iter().map(|g| g.tools.iter().map(|t| t.name()).collect()).collect()
        } else {
            toolbar.to_vec()
        };
        let mut groups: Vec<ToolGroup> = Vec::new();
        let mut used = HashSet::new();
        for names in &layout {
            let mut tools = Vec::new();
            for name in names {
                if let Some(id) = ToolId::parse(name)
                    && self.tools.contains_key(&id)
                    && used.insert(id)
                    && !hidden.contains(name)
                {
                    tools.push(id);
                }
            }
            if !tools.is_empty() {
                groups.push(ToolGroup::new(self.tools[&tools[0]].name().to_string(), tools));
            }
        }
        for default in &self.default_groups {
            for &id in default.tools.iter().filter(|&&t| !used.contains(&t) && !is_hidden(t)) {
                match groups.iter_mut().find(|g| g.tools.iter().any(|t| default.tools.contains(t))) {
                    Some(target) => target.tools.push(id),
                    None => groups.push(ToolGroup::new(default.name.clone(), vec![id])),
                }
            }
        }
        self.groups = groups;
    }

    /// The one-letter shortcuts (`HandleShortcut`): Shift goes on through the tools of the current group that share
    /// the letter.
    pub fn handle_shortcut(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        if modifiers.control || modifiers.alt {
            return false;
        }
        let Key::Letter(letter) = key else { return false };
        let letter = letter.to_ascii_uppercase();
        let matching: Vec<usize> = (0..self.groups.len()).filter(|&g| self.groups[g].tools.iter().any(|&t| shortcut(t) == Some(letter))).collect();
        if matching.is_empty() {
            return false;
        }
        let current_group = self.find_group(self.active);
        if modifiers.shift
            && let Some(cg) = current_group
            && matching.contains(&cg)
        {
            let candidates: Vec<ToolId> = self.groups[cg].tools.iter().copied().filter(|&t| shortcut(t) == Some(letter)).collect();
            // `IndexOf` is -1 when the active tool has another letter, so the first candidate comes next.
            let index = candidates.iter().position(|&t| t == self.active).map_or(-1, |i| i as i32);
            let next = candidates[((index + 1) as usize) % candidates.len()];
            self.select(host, next);
            return true;
        }
        let group = match current_group {
            Some(cg) if matching.contains(&cg) => cg,
            _ => matching[0],
        };
        let g = &self.groups[group];
        let target = if shortcut(g.current) == Some(letter) { g.current } else { *g.tools.iter().find(|&&t| shortcut(t) == Some(letter)).unwrap() };
        self.select(host, target);
        true
    }

    /// Hands a press to the active tool, or to Free Transform when it lands on the Move tool's transform controls.
    pub fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &super::ToolInput) {
        self.pointer_down_to(host, self.active, input);
    }

    /// [`Self::pointer_down`] for a given tool (C#'s test harness sends events to a tool that is not the active one).
    pub fn pointer_down_to(&mut self, host: &mut dyn EditorHost, tool: ToolId, input: &super::ToolInput) {
        let hand_off = self.tools.get(&tool).is_some_and(|t| t.transform_handle_at(host, input));
        if hand_off && self.begin_transform(host, TransformMode::Free, None) {
            self.with_tool(host, ToolId::FreeTransform, |t, h| t.pointer_down(h, input));
            return;
        }
        self.with_tool(host, tool, |t, h| t.pointer_down(h, input));
    }

    pub fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &super::ToolInput) {
        self.with_tool(host, self.active, |t, h| t.pointer_move(h, input));
    }

    pub fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &super::ToolInput) {
        self.with_tool(host, self.active, |t, h| t.pointer_up(h, input));
    }

    pub fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        self.with_tool(host, self.active, |t, h| t.key_down(h, key, modifiers)).unwrap_or(false)
    }

    pub fn key_up(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        self.with_tool(host, self.active, |t, h| t.key_up(h, key, modifiers)).unwrap_or(false)
    }

    /// Call just before drawing the active tool's overlay ([`Tool::prepare_overlay`]).
    pub fn prepare_overlay(&mut self, host: &mut dyn EditorHost) {
        self.with_tool(host, self.active, |t, h| t.prepare_overlay(h));
    }

    /// The active tool's overlay for this frame (`DrawOverlay`): [`Self::prepare_overlay`], then
    /// [`Tool::draw_overlay`] over the host's view. The window draws with this.
    pub fn draw_overlay(&mut self, host: &mut dyn EditorHost) -> Vec<super::OverlayItem> {
        self.prepare_overlay(host);
        let Some(view) = host.view().cloned() else { return Vec::new() };
        let mut overlay = super::Overlay::new(&view);
        self.active().draw_overlay(host, &mut overlay);
        overlay.items
    }

    /// A change in the active tool's options bar.
    pub fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: super::OptionValue) {
        self.with_tool(host, self.active, |t, h| t.set_option(h, id, value));
    }

    /// The active tool's Commit (Enter, the Commit button, the window's commit before another command).
    pub fn commit(&mut self, host: &mut dyn EditorHost) {
        self.with_tool(host, self.active, |t, h| t.commit(h));
    }

    pub fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.with_tool(host, self.active, |t, h| t.cancel(h));
    }

    /// A tick of the timer a tool started with [`EditorHost::start_timer`].
    pub fn timer_tick(&mut self, host: &mut dyn EditorHost, tool: ToolId) {
        self.with_tool(host, tool, |t, h| t.timer_tick(h));
    }

    /// Hands a finished [`super::BusyJob`]'s result back to the tool that started it.
    pub fn busy_finished(&mut self, host: &mut dyn EditorHost, tool: ToolId, result: super::BusyResult) {
        self.with_tool(host, tool, |t, h| t.busy_finished(h, result));
    }

    /// Hands the answer to a [`super::TextPrompt`] back to the tool that asked.
    pub fn answer_prompt(&mut self, host: &mut dyn EditorHost, tool: ToolId, answer: Option<String>) {
        self.with_tool(host, tool, |t, h| t.prompt_answered(h, answer));
    }
}
