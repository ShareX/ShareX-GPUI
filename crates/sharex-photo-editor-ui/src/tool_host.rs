//! The window as the tools' host (`PhotoEditorWindow : IEditorHost`, `CanvasView`'s pointer handling): the core's
//! [`ToolManager`] gets the canvas's presses, moves and releases, keys and shortcut letters, and draws its overlay;
//! what a tool asks of the window (a message, a prompt, a command, slow work, a timer) is done after the event.
//!
//! Tools see the core's [`DocumentView`]; the window keeps its own [`ViewState`] for the canvas (the same maths, both
//! ports of `DocumentView`), so a tool's view is set from it before each event and read back after (a tool may pan or
//! zoom, the Hand and Zoom tools do).

use crate::view::ViewState;
use crate::window::PhotoEditorWindow;
use gpui::{Context, CursorStyle, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Task, Window};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::document::PhotoDocument;
use sharex_photo_editor::geometry::{Point, RectI};
use sharex_photo_editor::layer::LayerId;
use sharex_photo_editor::resample::ResampleMethod;
use sharex_photo_editor::resources::{BrushPreset, GradientDefinition, PatternDefinition, FOREGROUND_TO_BACKGROUND};
use sharex_photo_editor::tools::view::{DocumentView, ScreenPoint};
use sharex_photo_editor::tools::{
    BusyJob, EditorCommand, EditorHost, Key, Modifiers, OverlayItem, TextPrompt, ToolCursor, ToolId, ToolInput, ToolManager, ToolSettings,
};
use std::collections::HashMap;
use tiny_skia::Pixmap;

/// What the window keeps for the tools: the manager (taken out while it handles an event), whether a press is being
/// dragged (`_toolPointerDown`) and where it was last, the airbrush timers, and the gradient and patterns tools fill
/// with.
pub(crate) struct ToolState {
    manager: Option<ToolManager>,
    /// The document the active tool was activated on (`ActivateView`'s Deactivate and Activate follow it).
    doc: Option<u64>,
    pub(crate) pointer_down: bool,
    last_doc: Point,
    timers: HashMap<ToolId, Task<()>>,
    gradient: GradientDefinition,
    pattern: Option<PatternDefinition>,
    patterns: Vec<PatternDefinition>,
    /// Slow work of a tool is running (`IsBusy`): the window takes no input meanwhile.
    pub(crate) busy: bool,
    /// The busy overlay's text (`_busyText`) and its progress, 0..1 as `f32` bits, set from the work's thread.
    pub(crate) busy_message: String,
    pub(crate) busy_progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// `_busyCount`: the jobs running; the editor is busy until the last one ends.
    busy_jobs: u32,
    /// The redraw loop that may run: a loop whose number isn't this one ends.
    busy_loop: u64,
    /// The active tool when the tools last handled something (`Tools.Active`), which `EndTextEditing` reads.
    active_tool: Option<ToolId>,
    /// Whether the active tool had an interaction under way when the tools last handled something
    /// (`Tools.Active.HasPendingOperation`), which Undo's `CanExecute` reads.
    pub(crate) pending: bool,
}

impl Default for ToolState {
    fn default() -> Self {
        ToolState {
            manager: None,
            doc: None,
            pointer_down: false,
            last_doc: Point::default(),
            timers: HashMap::new(),
            // `GradientDefinition.CreateDefault(foreground, background)`, resolved with the colours when read.
            gradient: GradientDefinition::two_color(Color::BLACK, Color::WHITE, FOREGROUND_TO_BACKGROUND),
            pattern: None,
            // `Patterns = PatternDefinition.CreateDefaults()`.
            patterns: PatternDefinition::create_defaults(),
            busy: false,
            busy_message: String::new(),
            busy_progress: Default::default(),
            busy_jobs: 0,
            busy_loop: 0,
            active_tool: None,
            pending: false,
        }
    }
}

/// What tools asked for during one event, done once it is over.
#[derive(Default)]
struct Effects {
    messages: Vec<String>,
    prompts: Vec<TextPrompt>,
    commands: Vec<EditorCommand>,
    busy: Vec<BusyJob>,
    start_timers: Vec<(ToolId, u32)>,
    stop_timers: Vec<ToolId>,
    status: Option<Option<String>>,
    /// The text box opened (true) or closed (false) during the event.
    text_box: Option<bool>,
}

/// The core's view of a document from the window's (`DocumentView` with the window's size and scaling).
pub(crate) fn tool_view(v: &ViewState, ants_phase: u8) -> DocumentView {
    let mut out = DocumentView::new(v.doc_width as i32, v.doc_height as i32);
    out.zoom = v.zoom;
    out.rotation = v.rotation;
    out.pan = ScreenPoint::new(v.pan.0, v.pan.1);
    out.viewport_width = v.viewport.0;
    out.viewport_height = v.viewport.1;
    out.render_scaling = v.render_scaling;
    out.ants_phase = ants_phase as f64;
    out.needs_fit = v.needs_fit;
    out
}

/// What a tool changed of the view, back into the window's; the document's size is the document's.
fn read_back(core: &DocumentView, v: &mut ViewState, doc: &PhotoDocument) {
    v.zoom = core.zoom;
    v.rotation = core.rotation;
    v.pan = (core.pan.x, core.pan.y);
    v.needs_fit = core.needs_fit;
    v.doc_width = doc.width() as f64;
    v.doc_height = doc.height() as f64;
}

/// `ResampleMethod` from the settings' name for it.
fn resample_method(r: crate::settings::Resample) -> ResampleMethod {
    let i = crate::settings::Resample::ALL.iter().position(|x| *x == r).unwrap_or(2);
    ResampleMethod::ALL[i]
}

fn resample_setting(m: ResampleMethod) -> crate::settings::Resample {
    let i = ResampleMethod::ALL.iter().position(|x| *x == m).unwrap_or(2);
    crate::settings::Resample::ALL[i]
}

/// The window, as a tool sees it during one event.
struct Host<'a> {
    w: &'a mut PhotoEditorWindow,
    /// The document the event is for: the active one, or the one a tool is being deactivated on.
    doc: Option<usize>,
    views: &'a mut Option<DocumentView>,
    fx: &'a mut Effects,
    /// The document's layer focus before the event, which the panels keep showing while a layer the event adds is
    /// being edited ([`crate::text_editing::PanelFreeze`]).
    before: Option<crate::text_editing::LayerFocus>,
}

impl EditorHost for Host<'_> {
    fn document(&self) -> Option<&PhotoDocument> {
        self.doc.map(|i| &self.w.docs[i].doc)
    }

    fn document_mut(&mut self) -> Option<&mut PhotoDocument> {
        self.doc.map(|i| &mut self.w.docs[i].doc)
    }

    fn view(&self) -> Option<&DocumentView> {
        self.views.as_ref()
    }

    fn view_mut(&mut self) -> Option<&mut DocumentView> {
        self.views.as_mut()
    }

    fn composite(&self) -> Option<&Pixmap> {
        self.doc.and_then(|i| self.w.docs[i].display.composite())
    }

    fn foreground(&self) -> Color {
        self.w.foreground
    }

    fn set_foreground(&mut self, color: Color) {
        self.w.set_foreground(color);
    }

    fn background(&self) -> Color {
        self.w.background
    }

    fn set_background(&mut self, color: Color) {
        self.w.set_background(color);
    }

    /// `InvalidateCanvas`: the area, 2 pixels larger, drawn again (all of it with none).
    fn invalidate_canvas(&mut self, area: Option<RectI>) {
        if let Some(i) = self.doc {
            let area = area.map(|mut r| {
                r.inflate(2, 2);
                r
            });
            self.w.docs[i].doc.invalidate(area);
        }
        // While a type layer is edited, the editing follows the layer (`TextEditing.sync`).
        if let Some(mut editor) = self.w.text_editing.take() {
            editor.core.sync(self);
            self.w.text_editing = Some(editor);
        }
    }

    fn invalidate_overlay(&mut self) {}

    /// `RefreshPanels`: the panels draw from the document each frame, but the Layers panel's header keeps its own state
    /// until then, and a new type layer being edited shows from then on ([`PhotoEditorWindow::panels_refreshed`]).
    fn refresh_panels(&mut self) {
        self.w.panels_refreshed(crate::text_editing::Refresh::All);
    }

    /// The options bar comes with #122 part 6c; it reads the active tool's options each frame.
    fn refresh_options(&mut self) {}

    fn set_status(&mut self, text: Option<String>) {
        self.fx.status = Some(text);
    }

    /// `GetSampleImage`: all visible layers, or the active pixel layer where it lies, or the active layer drawn.
    fn sample_image(&self, all_layers: bool) -> Pixmap {
        let Some(i) = self.doc else { return Pixmap::new(1, 1).expect("1 by 1") };
        let entry = &self.w.docs[i];
        let doc = &entry.doc;
        // `_view.Update(false)` first: the display's composite unless something is waiting to be drawn into it.
        let composite = || match entry.display.composite() {
            Some(c) if !entry.display.is_dirty() && !doc.has_changes() => c.clone(),
            _ => sharex_photo_editor::compositor::flatten(doc),
        };
        if all_layers {
            return composite();
        }
        match doc.active() {
            Some(layer) if layer.is_raster() => {
                let raster = layer.as_raster().expect("raster");
                let mut out = Pixmap::new(doc.width().max(1) as u32, doc.height().max(1) as u32).expect("document size");
                sharex_photo_editor::skia::draw(&mut out, raster.surface.pixmap(), raster.offset.x, raster.offset.y, sharex_photo_editor::skia::SkBlend::SrcOver, 255);
                out
            }
            Some(layer) if !layer.is_adjustment() => sharex_photo_editor::compositor::render_layer(doc, layer, true),
            _ => composite(),
        }
    }

    fn show_message(&mut self, text: String) {
        self.fx.messages.push(text);
    }

    fn prompt_text(&mut self, prompt: TextPrompt) {
        self.fx.prompts.push(prompt);
    }

    /// `Environment.UserName`.
    fn user_name(&self) -> String {
        std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default()
    }

    fn run_command(&mut self, command: EditorCommand) {
        self.fx.commands.push(command);
    }

    /// `Gradient`: the foreground presets follow the current colours.
    fn gradient(&self) -> GradientDefinition {
        self.w.tools.gradient.resolve_colors(self.w.foreground, self.w.background)
    }

    fn set_gradient(&mut self, gradient: GradientDefinition) {
        self.w.tools.gradient = gradient;
    }

    fn pattern(&self) -> Option<PatternDefinition> {
        self.w.tools.pattern.clone()
    }

    fn set_pattern(&mut self, pattern: Option<PatternDefinition>) {
        self.w.tools.pattern = pattern;
    }

    fn patterns(&self) -> &[PatternDefinition] {
        &self.w.tools.patterns
    }

    fn brush_presets(&self) -> Vec<BrushPreset> {
        self.w.brush_presets.clone()
    }

    fn start_timer(&mut self, tool: ToolId, interval_ms: u32) {
        self.fx.start_timers.push((tool, interval_ms));
    }

    fn stop_timer(&mut self, tool: ToolId) {
        self.fx.stop_timers.push(tool);
    }

    fn run_busy(&mut self, job: BusyJob) {
        self.fx.busy.push(job);
    }

    fn settings(&self) -> ToolSettings {
        let s = &self.w.settings;
        ToolSettings {
            show_guides: s.show_guides,
            lock_guides: s.lock_guides,
            move_auto_select: s.move_auto_select,
            move_auto_select_groups: s.move_auto_select_groups,
            move_show_transform_controls: s.move_show_transform_controls,
            default_resample: resample_method(s.default_resample),
        }
    }

    fn set_settings(&mut self, settings: ToolSettings) {
        let s = &mut self.w.settings;
        s.show_guides = settings.show_guides;
        s.lock_guides = settings.lock_guides;
        s.move_auto_select = settings.move_auto_select;
        s.move_auto_select_groups = settings.move_auto_select_groups;
        s.move_show_transform_controls = settings.move_show_transform_controls;
        s.default_resample = resample_setting(settings.default_resample);
    }

    fn is_text_editing(&self) -> bool {
        self.w.text_editing.is_some()
    }

    /// `BeginTextEditing`: any editing ends first (keeping its text); the box opens after the event.
    fn begin_text_editing(&mut self, layer: LayerId, is_new: bool) {
        self.end_text_editing(true);
        let Some(core) = sharex_photo_editor::tools::TextEditing::begin(self, layer, is_new) else { return };
        let mut editor = crate::text_editing::TextEditor::new(core);
        if is_new
            && let (Some(before), Some(i)) = (self.before.clone(), self.doc)
        {
            editor.panels = Some(crate::text_editing::PanelFreeze::new(&self.w.docs[i].doc, layer, before, self.w.view_mark(i)));
        }
        self.w.text_editing = Some(editor);
        self.fx.text_box = Some(true);
        sharex_photo_editor::tools::TextEditing::announce(self);
    }

    /// `EndTextEditing`, with the tool active then.
    fn end_text_editing(&mut self, commit: bool) {
        let Some(editor) = self.w.text_editing.take() else { return };
        let tool = self.w.tools.active_tool.unwrap_or(ToolId::Move);
        editor.core.end(self, tool, commit);
        self.fx.text_box = Some(false);
    }
}

/// `ToolInput.Modifiers`.
pub fn modifiers(m: &gpui::Modifiers) -> Modifiers {
    Modifiers { shift: m.shift, control: crate::menu_bar::ctrl_held(m), alt: m.alt, meta: m.platform }
}

/// The key a tool or shortcut sees for a keystroke (Avalonia's `Key`, the ones C# uses).
pub fn tool_key(k: &Keystroke) -> Key {
    let key = k.key.as_str();
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => return Key::Letter(c.to_ascii_uppercase()),
        (Some(c), None) if c.is_ascii_digit() => return Key::Digit(c as u8 - b'0'),
        (Some('['), None) => return Key::OpenBracket,
        (Some(']'), None) => return Key::CloseBracket,
        _ => {}
    }
    match key {
        "backspace" => Key::Back,
        "delete" => Key::Delete,
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        _ => Key::Other,
    }
}

/// `UpdateCursor`: the hand while Space is held, none while the brush outline shows (its size on screen 3 or more),
/// else the tool's.
pub fn cursor_style(cursor: ToolCursor, outline_on_screen: f64, space_held: bool) -> CursorStyle {
    if space_held {
        return CursorStyle::PointingHand;
    }
    if outline_on_screen >= 3.0 {
        return sharex_ui::cursor::hidden();
    }
    match cursor {
        ToolCursor::Arrow => CursorStyle::Arrow,
        ToolCursor::Move | ToolCursor::SizeAll => sharex_ui::cursor::size_all(),
        ToolCursor::Hand | ToolCursor::Rotate => CursorStyle::PointingHand,
        // `StandardCursorType.DragMove`.
        ToolCursor::Grab => sharex_ui::cursor::size_all(),
        ToolCursor::Text => CursorStyle::IBeam,
        ToolCursor::NotAllowed => CursorStyle::OperationNotAllowed,
        _ => sharex_ui::cursor::system_crosshair(),
    }
}

impl ToolState {
    /// Whether the manager was made (a tool was used): until then there is no tool to switch documents for.
    pub(crate) fn manager_made(&self) -> bool {
        self.manager.is_some()
    }
}

/// A toolbar slot: its tools with their names, the one it shows and that one's hint.
pub(crate) struct ToolbarGroup {
    pub tools: Vec<(ToolId, &'static str)>,
    pub current: ToolId,
    pub hint: &'static str,
}

impl PhotoEditorWindow {
    /// `Gradient`'s getter: the foreground presets follow the current colours.
    pub(crate) fn tools_gradient(&self) -> GradientDefinition {
        self.tools.gradient.resolve_colors(self.foreground, self.background)
    }

    /// `Gradient`'s setter.
    pub(crate) fn set_tools_gradient(&mut self, gradient: GradientDefinition) {
        self.tools.gradient = gradient;
    }

    /// The editor's patterns (`Patterns`).
    pub(crate) fn patterns(&self) -> &[PatternDefinition] {
        &self.tools.patterns
    }

    /// The current pattern (`Pattern`), if one was chosen.
    pub(crate) fn pattern(&self) -> Option<PatternDefinition> {
        self.tools.pattern.clone()
    }

    /// A defined pattern added to the list and made the current one (`Patterns.Add`, `Pattern = pattern`,
    /// `RefreshOptions`).
    pub(crate) fn add_pattern(&mut self, pattern: PatternDefinition) {
        self.tools.patterns.push(pattern.clone());
        self.tools.pattern = Some(pattern);
    }

    /// The active tool's hint, once the tools are made.
    pub(crate) fn tool_hint(&self) -> Option<String> {
        self.tools.manager.as_ref().map(|m| m.active().hint().to_string())
    }

    /// Runs `f` with the tool manager and the window as its host, then does what the tools asked for. The manager is
    /// made on first use (`new ToolManager(this)`).
    pub(crate) fn with_tools<R>(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut ToolManager, &mut dyn EditorHost) -> R) -> R {
        if self.tools.manager.is_none() {
            // Made before the event, so a tool the event selects counts as a change.
            self.run_tools(None, |_, _| ());
        }
        self.sync_tool_document(window, cx);
        let before = self.tools.manager.as_ref().map(|m| m.active_id());
        let (result, fx) = self.run_tools(self.active, f);
        self.apply_tool_effects(fx, window, cx);
        // `OnToolChanged`: another tool became the active one (`ActiveChanged` follows its `Activate`), so the status
        // bar shows its hint.
        let changed = self.tools.manager.as_ref().filter(|m| before != Some(m.active_id())).map(|m| m.active().hint());
        if let Some(hint) = changed {
            self.set_status(Some(hint.to_string()), cx);
        }
        cx.notify();
        result
    }

    /// The toolbar's groups and the active tool, the manager made first when no event has made it yet.
    pub(crate) fn tool_groups(&mut self) -> (Vec<ToolbarGroup>, ToolId) {
        // Reading the groups asks nothing of the window: no effects to apply.
        let (groups, _) = self.run_tools(None, |m, _| {
            let groups = m
                .groups()
                .iter()
                .map(|g| ToolbarGroup {
                    tools: g.tools.iter().map(|&id| (id, m.get(id).map_or("", |t| t.name()))).collect(),
                    current: g.current,
                    hint: m.get(g.current).map_or("", |t| t.hint()),
                })
                .collect();
            (groups, m.active_id())
        });
        groups
    }

    /// The options bar's content (`RefreshOptions`): the active tool, its name, its group's tools with their names
    /// and its options.
    pub(crate) fn tool_options(&mut self) -> (ToolId, &'static str, Vec<(ToolId, &'static str)>, Vec<sharex_photo_editor::tools::ToolOption>) {
        // Reading the options asks nothing of the window: no effects to apply.
        let (out, _) = self.run_tools(self.active, |m, h| {
            let id = m.active_id();
            let group = m
                .find_group(id)
                .map(|g| m.groups()[g].tools.iter().map(|&t| (t, m.get(t).map_or("", |t| t.name()))).collect())
                .unwrap_or_default();
            (id, m.active().name(), group, m.active().options(&*h))
        });
        out
    }

    /// A change in the options bar (`set` of an `OptionsBuilder` control).
    pub(crate) fn set_tool_option(&mut self, id: &'static str, value: sharex_photo_editor::tools::OptionValue, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        self.with_tools(window, cx, |m, h| m.set_option(h, id, value));
    }

    /// `ColorPickerDialog.ShowAsync(this, initial, title)`: the picker over the editor; `picked` gets the colour OK
    /// chose, back in the editor's window. Nothing while a tool's slow work runs (the busy overlay is modal).
    pub(crate) fn pick_color(
        &mut self,
        initial: sharex_photo_editor::color::Color,
        title: &str,
        picked: impl FnOnce(&mut Self, sharex_photo_editor::color::Color, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tools.busy {
            return;
        }
        let (handle, view) = (window.window_handle(), cx.entity().downgrade());
        // The editor is the picker's host: Add to Swatches adds to the editor's swatches (`RefreshPanels`).
        let swatches = view.clone();
        let add: std::rc::Rc<dyn Fn(sharex_photo_editor::color::Color, &mut gpui::App)> = std::rc::Rc::new(move |color, cx| {
            let _ = swatches.update(cx, |v, cx| {
                v.settings.swatches.push(crate::color_panels::setting_hex(color));
                v.panels_refreshed(crate::text_editing::Refresh::All);
                cx.notify();
            });
        });
        crate::color_picker::pick_color_with_swatches(
            handle,
            initial,
            title,
            Some(add),
            move |chosen, cx| {
                let Some(color) = chosen else { return };
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |v, cx| {
                        picked(v, color, window, cx);
                        cx.notify();
                    });
                });
            },
            cx,
        );
    }

    /// The active painting tool's brush as the Brushes panel shows it (`Tools.Active is BrushToolBase`).
    pub(crate) fn active_brush(&mut self) -> Option<crate::brushes_panel::BrushView> {
        let (view, _) = self.run_tools(self.active, |m, _| {
            let tool = m.active();
            tool.brush().map(|b| crate::brushes_panel::BrushView {
                tool: tool.id(),
                name: tool.name(),
                values: crate::brushes_panel::row_values(b),
                square: b.tip.shape == sharex_photo_editor::resources::BrushTipShape::Square,
                pressure_size: b.tip.pressure_size,
                pressure_opacity: b.tip.pressure_opacity,
            })
        });
        view
    }

    /// The Brush tool's tip, size, opacity and flow (`Tools.Get<BrushTool>()`), for Stroke Path.
    pub(crate) fn brush_tool_settings(&mut self) -> sharex_photo_editor::tools::BrushBase {
        let (base, _) = self.run_tools(None, |m, _| {
            m.get(ToolId::Brush).and_then(|t| t.brush()).map(|b| {
                let mut base = sharex_photo_editor::tools::BrushBase::default();
                base.tip = b.tip.clone();
                base.size = b.size;
                base.opacity = b.opacity;
                base.flow = b.flow;
                base
            })
        });
        base.unwrap_or_default()
    }

    /// The active painting tool's tip and size (`tool.Tip.Clone()`, `tool.Size`).
    pub(crate) fn active_brush_tip(&mut self) -> Option<(BrushPreset, f32)> {
        let (tip, _) = self.run_tools(self.active, |m, _| m.active().brush().map(|b| (b.tip.clone(), b.size)));
        tip
    }

    /// Changes the active painting tool's brush from the Brushes panel; the options bar and the outline follow
    /// (`RefreshOptions`, `InvalidateOverlay`).
    pub(crate) fn edit_active_brush(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut sharex_photo_editor::tools::BrushBase)) {
        if self.tools.busy {
            return;
        }
        self.with_tools(window, cx, |m, h| {
            let id = m.active_id();
            m.with_tool(h, id, |t, h| {
                if let Some(b) = t.brush_mut() {
                    f(b);
                    h.refresh_options();
                    h.invalidate_overlay();
                }
            });
        });
    }

    /// `Tools.Select(tool)`, from the toolbar.
    pub(crate) fn select_tool(&mut self, id: ToolId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        self.with_tools(window, cx, |m, h| m.select(h, id));
    }

    /// The tools, once a manager is made.
    pub(crate) fn tools_manager(&self) -> Option<&ToolManager> {
        self.tools.manager.as_ref()
    }

    /// `RebuildToolbar`: the toolbar's groups from the settings' layout and hidden tools (`ApplyLayout`).
    pub(crate) fn apply_toolbar_layout(&mut self) {
        let toolbar: Vec<Vec<String>> = self.settings.toolbar.iter().map(|g| g.tools.clone()).collect();
        if let Some(m) = self.tools.manager.as_mut() {
            m.apply_layout(&toolbar, &self.settings.hidden_tools);
        }
    }

    /// Runs `f` with the manager and the window as its host for document `doc`; what the tools asked for comes back.
    fn run_tools<R>(&mut self, doc: Option<usize>, f: impl FnOnce(&mut ToolManager, &mut dyn EditorHost) -> R) -> (R, Effects) {
        // The document's size is the document's (a crop changes it before the canvas is drawn again).
        let mut views = doc.map(|i| {
            let entry = &self.docs[i];
            let mut v = tool_view(&entry.view, entry.ants_phase);
            v.document_width = entry.doc.width();
            v.document_height = entry.doc.height();
            v
        });
        let mut fx = Effects::default();
        let manager = self.tools.manager.take();
        if let Some(m) = manager.as_ref() {
            self.tools.active_tool = Some(m.active_id());
        }
        let (manager, result) = {
            let before = doc.map(|i| crate::text_editing::LayerFocus::of(&self.docs[i].doc));
            let mut host = Host { w: self, doc, views: &mut views, fx: &mut fx, before };
            let mut manager = manager.unwrap_or_else(|| {
                // `new ToolManager(this)` then `ApplyLayout(Settings)`.
                let mut m = ToolManager::new(&host);
                let toolbar: Vec<Vec<String>> = host.w.settings.toolbar.iter().map(|g| g.tools.clone()).collect();
                m.apply_layout(&toolbar, &host.w.settings.hidden_tools);
                m
            });
            let result = f(&mut manager, &mut host);
            let pending = manager.active().has_pending_operation(&host);
            (manager, (result, pending))
        };
        let (result, pending) = result;
        self.tools.pending = pending;
        self.tools.manager = Some(manager);
        if let (Some(i), Some(core)) = (doc, views.as_ref()) {
            let entry = &mut self.docs[i];
            read_back(core, &mut entry.view, &entry.doc);
        }
        (result, fx)
    }

    /// `ActivateView`: when another document became the active one, the tool is deactivated on the one it was
    /// activated on (if it is still open) and activated on the new one, before the tool hears anything else.
    pub(crate) fn sync_tool_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.active_doc_id();
        if self.tools.doc == now {
            return;
        }
        if let Some(old) = self.tools.doc.take().and_then(|id| self.doc_index(id)) {
            let (_, fx) = self.run_tools(Some(old), |m, h| {
                let id = m.active_id();
                m.with_tool(h, id, |t, h| t.deactivate(h));
            });
            self.apply_tool_effects(fx, window, cx);
        }
        if self.active.is_some() {
            let (_, fx) = self.run_tools(self.active, |m, h| {
                let id = m.active_id();
                m.with_tool(h, id, |t, h| t.activate(h));
            });
            self.apply_tool_effects(fx, window, cx);
        }
        self.tools.doc = now;
    }

    /// `EndTextEditing` from outside the tools (a command, another document, a history change): the editing ends and
    /// its box closes; the keyboard goes back to the canvas.
    pub(crate) fn end_text_editing_now(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_editing.is_none() {
            return;
        }
        self.with_tools(window, cx, |_, h| h.end_text_editing(commit));
    }

    /// [`Self::end_text_editing_now`] where no window is at hand: the status the editing leaves applies, and the box
    /// closes; the keyboard stays where it is.
    pub(crate) fn finish_text_editing(&mut self, commit: bool, cx: &mut Context<Self>) {
        if self.text_editing.is_none() {
            return;
        }
        let (_, fx) = self.run_tools(self.active, |_, h| h.end_text_editing(commit));
        if let Some(text) = fx.status {
            let text = text.or_else(|| self.tools.manager.as_ref().map(|m| m.active().hint().to_string()));
            self.set_status(text, cx);
        }
        if fx.text_box.is_some() {
            self.close_text_box(None, cx);
        }
    }

    fn apply_tool_effects(&mut self, fx: Effects, window: &mut Window, cx: &mut Context<Self>) {
        match fx.text_box {
            Some(true) if self.text_editing.is_some() => self.open_text_box(window, cx),
            Some(_) => self.close_text_box(Some(window), cx),
            None => {}
        }
        if let Some(text) = fx.status {
            // `SetStatus(null)` shows the tool's hint.
            let text = text.or_else(|| self.tools.manager.as_ref().map(|m| m.active().hint().to_string()));
            self.set_status(text, cx);
        }
        for text in fx.messages {
            self.show_message(text, window, cx);
        }
        for prompt in fx.prompts {
            self.prompt_tool_text(prompt, window, cx);
        }
        for command in fx.commands {
            self.run_tool_command(command, window, cx);
        }
        for tool in fx.stop_timers {
            self.tools.timers.remove(&tool);
        }
        for (tool, interval) in fx.start_timers {
            // The airbrush: `ToolManager.TimerTick` every `interval` while the timer runs.
            let task = cx.spawn_in(window, async move |this, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(interval.max(1) as u64)).await;
                if this.update_in(cx, |v, window, cx| v.with_tools(window, cx, |m, h| m.timer_tick(h, tool))).is_err() {
                    break;
                }
            });
            self.tools.timers.insert(tool, task);
        }
        for job in fx.busy {
            self.run_tool_busy(job, window, cx);
        }
    }

    /// `PromptText`: the editor's prompt, its answer back to the tool.
    fn prompt_tool_text(&mut self, prompt: TextPrompt, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let tool = prompt.tool;
        crate::dialogs::prompt_with(window.window_handle(), prompt.title, prompt.label, prompt.initial, prompt.multiline, move |answer, cx| {
            let _ = handle.update(cx, |v, window, cx| v.with_tools(window, cx, |m, h| m.answer_prompt(h, tool, answer)));
        }, cx);
    }

    /// `RunBusyAsync`'s start: the window takes no input, and the overlay shows `message` over a progress bar at 0,
    /// redrawn as the returned cell (0..1 as `f32` bits, written from the work's thread) moves, until [`Self::end_busy`].
    pub(crate) fn begin_busy(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        // One bar for every job, as C#'s `_busyProgress`: each start resets it, and any job's report moves it.
        let progress = self.tools.busy_progress.clone();
        progress.store(0f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        self.tools.busy_jobs += 1;
        self.tools.busy = true;
        self.tools.busy_message = message.to_string();
        // One redraw loop while anything is busy: a new one when the first job starts, ending an older one.
        if self.tools.busy_jobs == 1 {
            self.tools.busy_loop += 1;
            let token = self.tools.busy_loop;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    let running = this
                        .update(cx, |v, cx| {
                            let running = v.tools.busy && v.tools.busy_loop == token;
                            if running {
                                cx.notify();
                            }
                            running
                        })
                        .unwrap_or(false);
                    if !running {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
        progress
    }

    /// `RunBusyAsync`'s end: when the last job ends, input again and the overlay gone.
    pub(crate) fn end_busy(&mut self, cx: &mut Context<Self>) {
        self.tools.busy_jobs = self.tools.busy_jobs.saturating_sub(1);
        self.tools.busy = self.tools.busy_jobs > 0;
        cx.notify();
    }

    /// `RunBusyAsync`: the work off this thread under the busy overlay, the result back to the tool; no input
    /// meanwhile.
    fn run_tool_busy(&mut self, job: BusyJob, window: &mut Window, cx: &mut Context<Self>) {
        let BusyJob { tool, message, work } = job;
        let progress = self.begin_busy(&message, window, cx);
        let started_on = self.active_doc_id();
        let task = sharex_ui::large_stack::spawn("photo-editor-tool-busy", move || {
            work(&mut |p| progress.store(p.to_bits(), std::sync::atomic::Ordering::Relaxed))
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.end_busy(cx);
                let result = match outcome {
                    Ok(result) => result,
                    Err(e) => {
                        let text = sharex_l10n::tr(sharex_l10n::photo_editor::PhotoEditorWindow_OperationFailed)
                            .replacen("{0}", message.trim_end_matches('.'), 1)
                            .replacen("{1}", &e.to_string(), 1);
                        v.show_message(text, window, cx);
                        cx.notify();
                        return;
                    }
                };
                // The window took no input meanwhile, so the document is still the active one; if it went, the result
                // has nowhere to go.
                if v.active.map(|i| v.docs[i].id) == started_on {
                    v.with_tools(window, cx, |m, h| m.busy_finished(h, tool, result));
                } else {
                    log::warn!("Photo editor: {tool:?}'s work finished after its document stopped being the active one; its result is dropped");
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What a tool asks the window to run (`RunCommand`).
    fn run_tool_command(&mut self, command: EditorCommand, window: &mut Window, cx: &mut Context<Self>) {
        let fg = self.foreground;
        match command {
            EditorCommand::SelectSubject => self.execute("select.subject", window, cx),
            // The options bar's button calls `SelectAndMask` itself (not through `CanExecute`), so with no selection
            // it says "Make a selection first".
            EditorCommand::SelectAndMask => {
                if !Self::dialog_open(window, cx) && !self.tools.busy {
                    self.select_and_mask(window, cx);
                }
            }
            EditorCommand::AlignLayers(a) => {
                if let Some(i) = self.active {
                    let outcome = self.docs[i].doc.align_layers(a);
                    if matches!(outcome, sharex_photo_editor::commands::CommandOutcome::Committed(_)) {
                        self.docs[i].doc.invalidate(None);
                    }
                }
            }
            EditorCommand::PathToSelection => self.run_panel(crate::panel_commands::path_to_selection, window, cx),
            EditorCommand::PathToShape => self.run_panel(|d| Ok(crate::panel_commands::path_to_shape(d, fg)), window, cx),
            EditorCommand::PathToVectorMask => self.run_panel(|d| Ok(crate::panel_commands::path_to_vector_mask(d)), window, cx),
            EditorCommand::RotateCanvasOrLayer { degrees, canvas } => self.rotate_canvas_or_layer(degrees, canvas, window, cx),
            EditorCommand::PlaceIntoFrame => self.place_into_frame(window, cx),
            EditorCommand::EditGradient => {
                if !Self::dialog_open(window, cx) && !self.tools.busy {
                    self.edit_tool_gradient(window, cx);
                }
            }
        }
    }

    /// `CreateInput`: the pointer on the canvas, in screen units and in the document (snapped).
    fn tool_input(&mut self, position: gpui::Point<gpui::Pixels>, buttons: (bool, bool), pressed: bool, m: &gpui::Modifiers, click_count: usize) -> Option<ToolInput> {
        let i = self.active?;
        let g = self.canvas_geometry();
        let screen = ((f32::from(position.x) - g.0) as f64, (f32::from(position.y) - g.1) as f64);
        let d = self.docs[i].view.screen_to_doc(screen);
        let doc = self.snap(Point::new(d.0 as f32, d.1 as f32));
        self.tools.last_doc = doc;
        Some(ToolInput {
            doc,
            screen: ScreenPoint::new(screen.0, screen.1),
            pressure: 1.0,
            left_button: buttons.0,
            right_button: buttons.1,
            is_pressed: pressed,
            modifiers: modifiers(m),
            click_count: click_count as i32,
        })
    }

    /// `Snap`: within 6 screen pixels of a guide, a grid line or the document's edges, as the settings ask.
    pub(crate) fn snap(&self, p: Point) -> Point {
        let (Some(i), s) = (self.active, &self.settings) else { return p };
        if !s.snap {
            return p;
        }
        let doc = &self.docs[i].doc;
        let tolerance = 6.0 / self.docs[i].view.zoom as f32;
        let axis = |value: f32, horizontal: bool| {
            let (mut best, mut distance) = (value, tolerance);
            let mut try_at = |c: f32| {
                let d = (c - value).abs();
                if d < distance {
                    distance = d;
                    best = c;
                }
            };
            if s.snap_to_guides && s.show_guides {
                for g in doc.guides.iter().filter(|g| g.horizontal == horizontal) {
                    try_at(g.position);
                }
            }
            if s.snap_to_grid && s.show_grid {
                let step = (s.grid_spacing / s.grid_subdivisions.max(1) as f32).max(1.0);
                try_at((value / step).round() * step);
            }
            if s.snap_to_document {
                try_at(0.0);
                try_at(if horizontal { doc.height() } else { doc.width() } as f32);
            }
            best
        };
        Point::new(axis(p.x, false), axis(p.y, true))
    }

    /// `OnPointerPressed` with the left button (no Space): the tool's press, the pointer kept until it is released.
    pub(crate) fn tool_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        let Some(input) = self.tool_input(e.position, (true, false), true, &e.modifiers, e.click_count) else { return };
        self.tools.pointer_down = true;
        self.with_tools(window, cx, |m, h| m.pointer_down(h, &input));
        self.cursor_info = crate::documents::cursor_info((input.doc.x as f64, input.doc.y as f64));
    }

    /// `OnPointerMoved`: the tool's move, with the button held or not; a move with no button down while a press is
    /// being dragged ends it, as losing the pointer does (`OnPointerCaptureLost`).
    pub(crate) fn tool_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy || self.active.is_none() {
            return;
        }
        if self.tools.pointer_down && e.pressed_button != Some(MouseButton::Left) {
            self.tool_capture_lost(window, cx);
            return;
        }
        let down = self.tools.pointer_down;
        let Some(input) = self.tool_input(e.position, (down, e.pressed_button == Some(MouseButton::Right)), down, &e.modifiers, 1) else { return };
        self.with_tools(window, cx, |m, h| m.pointer_move(h, &input));
        // `UpdateStatusForPointer` with the snapped point.
        self.cursor_info = crate::documents::cursor_info((input.doc.x as f64, input.doc.y as f64));
        self.last_doc_point = (input.doc.x as f64, input.doc.y as f64);
    }

    /// `OnPointerReleased`: the tool's release after its press.
    pub(crate) fn tool_release(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.tools.pointer_down, false) {
            return;
        }
        let Some(input) = self.tool_input(e.position, (true, false), false, &e.modifiers, 1) else { return };
        self.with_tools(window, cx, |m, h| m.pointer_up(h, &input));
    }

    /// `OnPointerCaptureLost`: the drag ends at the last document point.
    pub(crate) fn tool_capture_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.tools.pointer_down, false) {
            return;
        }
        let Some(i) = self.active else { return };
        let doc = self.tools.last_doc;
        let s = self.docs[i].view.doc_to_screen_point((doc.x as f64, doc.y as f64));
        let input = ToolInput { doc, screen: ScreenPoint::new(s.0, s.1), is_pressed: false, ..Default::default() };
        self.with_tools(window, cx, |m, h| m.pointer_up(h, &input));
    }

    /// `Tools.Active.KeyDown`, before the editor's commands; returns whether the tool took the key.
    pub(crate) fn tool_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tools.busy || self.active.is_none() {
            return false;
        }
        let (key, m) = (tool_key(&e.keystroke), modifiers(&e.keystroke.modifiers));
        self.with_tools(window, cx, |t, h| t.key_down(h, key, m))
    }

    /// `Tools.Active.KeyUp`.
    pub(crate) fn tool_key_up(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy || self.active.is_none() {
            return;
        }
        let (key, m) = (tool_key(k), modifiers(&k.modifiers));
        self.with_tools(window, cx, |t, h| t.key_up(h, key, m));
    }

    /// `Tools.HandleShortcut`: a tool's letter selects it (Shift cycles its group).
    pub(crate) fn tool_shortcut(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (key, m) = (tool_key(k), modifiers(&k.modifiers));
        self.with_tools(window, cx, |t, h| t.handle_shortcut(h, key, m))
    }

    /// The tool's overlay this frame (`Tools.Active.DrawOverlay`), and the brush outline's diameter on screen.
    pub(crate) fn tool_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (Vec<OverlayItem>, f64) {
        if self.active.is_none() || self.tools.manager.is_none() {
            return (Vec::new(), 0.0);
        }
        // `render` synced the tool's document before drawing (a notify while drawing schedules no frame).
        let _ = (window, cx);
        // Built without the side effects of an event: nothing to apply.
        let ((items, outline), _) = self.run_tools(self.active, |m, h| {
            m.prepare_overlay(h);
            let items = m.draw_overlay(h);
            let outline = m.active().brush_outline_size(&*h) as f64;
            (items, outline)
        });
        let zoom = self.active.map_or(1.0, |i| self.docs[i].view.zoom);
        (items, outline * zoom)
    }

    /// The active tool (Move until the manager is made).
    pub(crate) fn active_tool(&self) -> ToolId {
        self.tools.manager.as_ref().map_or(ToolId::Move, |m| m.active_id())
    }

    /// The canvas's cursor (`UpdateCursor`).
    pub(crate) fn tool_cursor(&self, outline_on_screen: f64) -> CursorStyle {
        let cursor = self.tools.manager.as_ref().map_or(ToolCursor::default(), |m| m.active().cursor());
        cursor_style(cursor, outline_on_screen, self.space_held())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_reach_tools_as_avalonia_names_them() {
        let k = |s: &'static str| Keystroke::parse(s).unwrap();
        assert_eq!(tool_key(&k("b")), Key::Letter('B'));
        assert_eq!(tool_key(&k("shift-b")), Key::Letter('B'));
        assert_eq!(tool_key(&k("5")), Key::Digit(5));
        assert_eq!(tool_key(&k("[")), Key::OpenBracket);
        assert_eq!(tool_key(&k("escape")), Key::Escape);
        assert_eq!(tool_key(&k("f5")), Key::Other);
    }

    #[test]
    fn the_cursor_follows_space_the_brush_outline_and_the_tool() {
        assert_eq!(cursor_style(ToolCursor::Brush, 10.0, true), CursorStyle::PointingHand);
        assert_eq!(cursor_style(ToolCursor::Brush, 3.0, false), sharex_ui::cursor::hidden());
        assert_eq!(cursor_style(ToolCursor::Brush, 2.9, false), sharex_ui::cursor::system_crosshair());
        assert_eq!(cursor_style(ToolCursor::Text, 0.0, false), CursorStyle::IBeam);
        assert_eq!(cursor_style(ToolCursor::Move, 0.0, false), sharex_ui::cursor::size_all());
    }

    #[test]
    fn a_tools_view_is_the_windows_and_comes_back() {
        let mut v = ViewState::new(400, 300);
        v.set_viewport(800.0, 600.0, 1.25);
        v.zoom = 2.0;
        v.pan = (10.0, -5.0);
        let mut core = tool_view(&v, 3);
        assert_eq!((core.document_width, core.zoom, core.pan.x, core.viewport_width, core.render_scaling, core.ants_phase), (400, 2.0, 10.0, 800.0, 1.25, 3.0));
        // The same matrix.
        let p = core.doc_to_screen(Point::new(7.0, 9.0));
        let q = v.doc_to_screen_point((7.0, 9.0));
        assert!((p.x - q.0).abs() < 1e-9 && (p.y - q.1).abs() < 1e-9);
        core.zoom = 4.0;
        core.pan = ScreenPoint::new(1.0, 2.0);
        let doc = PhotoDocument::new(400, 300);
        read_back(&core, &mut v, &doc);
        assert_eq!((v.zoom, v.pan), (4.0, (1.0, 2.0)));
    }

    #[test]
    fn resample_names_match() {
        for (n, r) in crate::settings::Resample::ALL.iter().enumerate() {
            assert_eq!(resample_setting(resample_method(*r)), *r, "{n}");
        }
    }
}
