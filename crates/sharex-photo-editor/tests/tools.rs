//! The tool framework and the first tools against goldens written from the C# core: every scripted scenario in
//! `tools_cases.txt` runs here as it ran in C#, through a host like the one C# ran it in, and the state after each
//! step, the options bar included, is compared with `tools.txt`.

mod common;

use std::collections::HashMap;
use std::fmt::Write;

use common::*;
use sharex_photo_editor::color::Color;
use sharex_photo_editor::tiny_skia::Pixmap;
use sharex_photo_editor::tools::*;
use sharex_photo_editor::imaging::mask_ops;
use sharex_photo_editor::resources::{FOREGROUND_TO_BACKGROUND, GradientDefinition, PatternDefinition};
use sharex_photo_editor::items::AlphaChannel;
use sharex_photo_editor::commands::LayerAlignment;
use sharex_photo_editor::items::Guide;
use sharex_photo_editor::document::ActivePath;
use sharex_photo_editor::text::TextContent;
use sharex_photo_editor::vector::{NamedPath, PathAnchor, SubPath, VectorPath};
use sharex_photo_editor::{BrushPreset, Layer, LayerContent, Matrix, PhotoDocument, Point, PointI, RectI, compositor};

fn d(v: f64) -> String {
    format!("d{:016x}", v.to_bits())
}

fn q(s: Option<&str>) -> String {
    match s {
        None => "-".into(),
        Some(s) => format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")),
    }
}

fn hex(c: Color) -> String {
    format!("{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
}

/// `(decimal)value` then back to double. .NET 11 converts a double to decimal with up to 29 digits, so the value
/// comes back unchanged.
fn through_decimal(v: f64) -> f64 {
    v
}

/// An editor host like the one C# ran the scenarios in.
struct TestHost {
    document: Option<PhotoDocument>,
    view: Option<DocumentView>,
    foreground: Color,
    background: Color,
    canvas: i32,
    overlay: i32,
    panels: i32,
    options: i32,
    messages: i32,
    status: Option<String>,
    last_message: Option<String>,
    prompt: Option<TextPrompt>,
    busy: Option<String>,
    /// A finished busy job, handed to the manager after the event.
    pending: Option<(ToolId, BusyResult)>,
    commands: Vec<EditorCommand>,
    gradient: GradientDefinition,
    pattern: Option<PatternDefinition>,
    patterns: Vec<PatternDefinition>,
    timer: Option<ToolId>,
    settings: ToolSettings,
    /// The window's in-place text editing.
    editing: Option<TextEditing>,
    /// The manager's active tool (`Tools.Active`), which ending the text editing reads.
    active_tool: ToolId,
    fonts: &'static [String],
}

/// C#'s font list on the machine that wrote the goldens (`tools_fonts.txt`).
fn golden_fonts() -> &'static [String] {
    static FONTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| read_text("tools_fonts.txt").lines().map(str::to_string).collect())
}

impl TestHost {
    fn new() -> Self {
        Self {
            document: None,
            view: None,
            foreground: Color::BLACK,
            background: Color::WHITE,
            canvas: 0,
            overlay: 0,
            panels: 0,
            options: 0,
            messages: 0,
            status: None,
            last_message: None,
            prompt: None,
            busy: None,
            pending: None,
            commands: Vec::new(),
            gradient: GradientDefinition::two_color(Color::BLACK, Color::WHITE, FOREGROUND_TO_BACKGROUND),
            pattern: None,
            patterns: vec![PatternDefinition { name: "Test".into(), tile: std::sync::Arc::new(pixmap(1, 7, 5)) }],
            timer: None,
            settings: ToolSettings::default(),
            editing: None,
            active_tool: ToolId::Move,
            fonts: golden_fonts(),
        }
    }
}

impl EditorHost for TestHost {
    fn document(&self) -> Option<&PhotoDocument> {
        self.document.as_ref()
    }
    fn document_mut(&mut self) -> Option<&mut PhotoDocument> {
        self.document.as_mut()
    }
    fn view(&self) -> Option<&DocumentView> {
        self.view.as_ref()
    }
    fn view_mut(&mut self) -> Option<&mut DocumentView> {
        self.view.as_mut()
    }
    fn composite(&self) -> Option<&Pixmap> {
        // C#'s view has no composite outside a window either.
        None
    }
    fn foreground(&self) -> Color {
        self.foreground
    }
    fn set_foreground(&mut self, color: Color) {
        self.foreground = color;
    }
    fn background(&self) -> Color {
        self.background
    }
    fn set_background(&mut self, color: Color) {
        self.background = color;
    }
    fn invalidate_canvas(&mut self, _area: Option<sharex_photo_editor::RectI>) {
        self.canvas += 1;
        // As the window does when it redraws during the editing.
        if let Some(mut editing) = self.editing.take() {
            editing.sync(self);
            self.editing = Some(editing);
        }
    }
    fn invalidate_overlay(&mut self) {
        self.overlay += 1;
    }
    fn refresh_panels(&mut self) {
        self.panels += 1;
    }
    fn refresh_options(&mut self) {
        self.options += 1;
    }
    fn set_status(&mut self, text: Option<String>) {
        self.status = text;
    }
    fn sample_image(&self, _all_layers: bool) -> Pixmap {
        compositor::flatten(self.document.as_ref().unwrap())
    }
    fn show_message(&mut self, text: String) {
        self.messages += 1;
        self.last_message = Some(text);
    }
    fn prompt_text(&mut self, prompt: TextPrompt) {
        self.prompt = Some(prompt);
    }
    fn user_name(&self) -> String {
        "Tester".into()
    }
    fn run_command(&mut self, command: EditorCommand) {
        self.commands.push(command);
    }
    fn gradient(&self) -> GradientDefinition {
        self.gradient.clone()
    }
    fn set_gradient(&mut self, gradient: GradientDefinition) {
        self.gradient = gradient;
    }
    fn pattern(&self) -> Option<PatternDefinition> {
        self.pattern.clone()
    }
    fn set_pattern(&mut self, pattern: Option<PatternDefinition>) {
        self.pattern = pattern;
    }
    fn patterns(&self) -> &[PatternDefinition] {
        &self.patterns
    }
    fn brush_presets(&self) -> Vec<BrushPreset> {
        BrushPreset::defaults()
    }
    fn start_timer(&mut self, tool: ToolId, _interval_ms: u32) {
        self.timer = Some(tool);
    }
    fn stop_timer(&mut self, _tool: ToolId) {
        self.timer = None;
    }
    /// Run at once, as the C# host did.
    fn run_busy(&mut self, job: BusyJob) {
        self.busy = Some(job.message);
        let result = (job.work)(&mut |_| {});
        self.pending = Some((job.tool, result));
    }
    fn settings(&self) -> ToolSettings {
        self.settings
    }
    fn set_settings(&mut self, settings: ToolSettings) {
        self.settings = settings;
    }
    fn is_text_editing(&self) -> bool {
        self.editing.is_some()
    }
    /// As the window does: any editing ends first.
    fn begin_text_editing(&mut self, layer: sharex_photo_editor::LayerId, is_new: bool) {
        self.end_text_editing(true);
        self.editing = TextEditing::begin(self, layer, is_new);
        if self.editing.is_some() {
            TextEditing::announce(self);
        }
    }
    fn end_text_editing(&mut self, commit: bool) {
        if let Some(e) = self.editing.take() {
            let tool = self.active_tool;
            e.end(self, tool, commit);
        }
    }
    fn font_families(&self) -> &[String] {
        self.fonts
    }
}

/// The options bar flattened as the C# controls were flattened for the goldens: each control with the option it came
/// from, and the value a click on it sets when that is not a plain click.
fn flatten(options: &[ToolOption]) -> Vec<(&'static str, String, Option<OptionValue>)> {
    let tip = |t: &Option<String>| format!("tip={}", q(t.as_deref()));
    let mut out = Vec::new();
    for o in options {
        let mut push = |id: &'static str, text: String| out.push((id, text, None));
        match o {
            ToolOption::Label { text, tooltip } => push("", format!("text {} {}", q(Some(text)), tip(tooltip))),
            ToolOption::Separator => push("", "separator".into()),
            ToolOption::Number { id, label, min, max, value, format, suffix, increment, width, tooltip, enabled } => {
                if !label.is_empty() {
                    push(id, format!("text {} {}", q(Some(label)), tip(tooltip)));
                }
                let v = through_decimal(value.clamp(*min, *max));
                let disabled = if *enabled { "" } else { " disabled" };
                push(id, format!("number {} {} {} {format} {} {} {}{disabled}", d(*min), d(*max), d(v), d(*increment), d(*width), tip(tooltip)));
                if let Some(s) = suffix {
                    push(id, format!("suffix {} tip=-", q(Some(s))));
                }
                if max - min <= 5000.0 {
                    push(id, "icon photo-editor/chevron-down tip=- active=0".into());
                }
            }
            ToolOption::Combo { id, label, items, selected, width, tooltip } => {
                if let Some(l) = label {
                    push(id, format!("text {} tip=-", q(Some(l))));
                }
                push(id, format!("combo {} {selected} [{}] {}", d(*width), items.join("|"), tip(tooltip)));
            }
            ToolOption::Check { id, text, value, tooltip } => push(id, format!("check {} {} {}", q(Some(text)), *value as i32, tip(tooltip))),
            ToolOption::Button { id, text, tooltip } => push(id, format!("button {} {}", q(Some(text)), tip(tooltip))),
            ToolOption::IconButton { id, icon, tooltip, active } => push(id, format!("icon {icon} tip={} active={}", q(Some(tooltip)), *active as i32)),
            ToolOption::Text { id, label, value, width } => {
                if let Some(l) = label {
                    push(id, format!("text {} tip=-", q(Some(l))));
                }
                push(id, format!("textbox {} {}", q(Some(value)), d(*width)));
            }
            ToolOption::ColorButton { id, tooltip, value, none, .. } => {
                push(id, format!("color {} tip={}", if *none { "none".into() } else { hex(*value) }, q(Some(tooltip))))
            }
            ToolOption::BrushPicker { id, size, .. } => push(id, format!("brush {} tip={}", picker_size_text(*size), q(Some(sharex_l10n::tr(sharex_l10n::photo_editor::OptionsBuilder_BrushPresetPickerTip))))),
            ToolOption::SelectionMode { id, value } => {
                for (mode, icon) in SELECTION_MODES {
                    let text = format!("icon {icon} tip={} active={}", q(Some(selection_mode_tip(mode))), (mode == *value) as i32);
                    out.push((id, text, Some(OptionValue::Selection(mode))));
                }
            }
        }
    }
    out
}

/// The value an option shows now, to skip a change the C# control would not report.
fn current(options: &[ToolOption], id: &str) -> Option<OptionValue> {
    options.iter().find_map(|o| match o {
        ToolOption::Number { id: i, value, min, max, .. } if *i == id => Some(OptionValue::Number(through_decimal(value.clamp(*min, *max)))),
        ToolOption::Combo { id: i, selected, .. } if *i == id => Some(OptionValue::Index(*selected)),
        ToolOption::Check { id: i, value, .. } if *i == id => Some(OptionValue::Bool(*value)),
        ToolOption::Text { id: i, value, .. } if *i == id => Some(OptionValue::Text(value.clone())),
        _ => None,
    })
}

fn mods(m: &str) -> Modifiers {
    Modifiers { shift: m.contains('S'), control: m.contains('C'), alt: m.contains('A'), meta: false }
}

fn key(name: &str) -> Key {
    match name {
        "Escape" => Key::Escape,
        "Enter" => Key::Enter,
        "Back" => Key::Back,
        "Delete" => Key::Delete,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "OemOpenBrackets" => Key::OpenBracket,
        "OemCloseBrackets" => Key::CloseBracket,
        d if d.len() == 2 && d.starts_with('D') => Key::Digit(d[1..].parse().unwrap()),
        l if l.len() == 1 => Key::Letter(l.chars().next().unwrap()),
        other => panic!("key {other}"),
    }
}

fn num(s: &str) -> f64 {
    s.parse().unwrap()
}

fn run_tools(n: usize, script: &str, out: &mut String, masks: &mut HashMap<String, Vec<u8>>, layers: &mut HashMap<String, Vec<u8>>) {
    let mut last_selection = "-".to_string();
    let (mut last_layer, mut last_mask): (Option<String>, String) = (None, "-".to_string());
    let mut host = TestHost::new();
    let mut manager = ToolManager::new(&host);
    let mut tool: Option<ToolId> = None;
    let mut step = 0;
    for raw in script.split(';') {
        let raw = raw.trim();
        let a: Vec<&str> = raw.split(' ').collect();
        let mut extra: Option<String> = None;
        // Ending the text editing reads the manager's active tool, as C#'s window reads `Tools.Active`.
        host.active_tool = manager.active_id();
        match a[0] {
            "doc" => {
                let (w, h) = (a[1].parse().unwrap(), a[2].parse().unwrap());
                // The shape and type tools share their settings, as C#'s statics; each case starts from their defaults.
                set_shape_settings(ShapeSettings::default());
                set_type_settings(TextContent::default());
                let mut doc = PhotoDocument::with_options(w, h, 72.0, false, None);
                doc.title = "Test".into();
                let root = doc.root().id();
                let layer = raster_at("Base", 0, w, h, 0, 0);
                let id = layer.id();
                doc.add_to_group(root, layer, None);
                doc.active_layer = Some(id);
                doc.init_history("Open");
                host.view = Some(DocumentView::new(w, h));
                host.document = Some(doc);
                continue;
            }
            "viewport" => {
                let v = host.view.as_mut().unwrap();
                (v.viewport_width, v.viewport_height, v.render_scaling) = (num(a[1]), num(a[2]), num(a[3]));
                continue;
            }
            "tool" => {
                tool = Some(ToolId::parse(a[1]).unwrap());
                continue;
            }
            "lockpixels" | "unlock" | "hide" | "show" | "background" | "addmask" => {
                let doc = host.document.as_mut().unwrap();
                let (w, h) = (doc.width(), doc.height());
                let id = doc.active_layer.unwrap();
                let layer = doc.find_layer_mut(id).unwrap();
                match a[0] {
                    "lockpixels" => layer.lock_pixels = true,
                    "unlock" => layer.lock_pixels = false,
                    "hide" => layer.visible = false,
                    "show" => layer.visible = true,
                    "background" => {
                        layer.is_background = true;
                        layer.name = sharex_l10n::tr(sharex_l10n::photo_editor::LayerNames_Background).into();
                    }
                    _ => {
                        layer.mask = Some(mask_sized(0, w, h));
                        doc.editing_mask = true;
                    }
                }
                continue;
            }
            "bg" => {
                let v = u32::from_str_radix(&a[1][1..], 16).unwrap();
                host.background = Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8);
                continue;
            }
            "locktransparency" => {
                let doc = host.document.as_mut().unwrap();
                let id = doc.active_layer.unwrap();
                doc.find_layer_mut(id).unwrap().lock_transparency = true;
                continue;
            }
            "nosource" => {
                host.document.as_mut().unwrap().history_mut().set_source(None);
                continue;
            }
            "channel" => {
                let doc = host.document.as_mut().unwrap();
                let (w, h) = (doc.width(), doc.height());
                doc.channels.push(AlphaChannel { name: "Alpha 1".into(), mask: mask_sized(1, w, h), visible: false });
                doc.active_channel = Some(doc.channels.len() - 1);
                continue;
            }
            "brushpreset" => {
                let preset = BrushPreset::defaults()[a[1].parse::<usize>().unwrap()].clone();
                manager.get_mut(tool.unwrap()).unwrap().set_option(&mut host, "brush", OptionValue::Brush(preset));
            }
            "brushsize" => manager.get_mut(tool.unwrap()).unwrap().set_option(&mut host, "brushsize", OptionValue::Number(num(a[1]))),
            "brushhardness" => manager.get_mut(tool.unwrap()).unwrap().set_option(&mut host, "brushhardness", OptionValue::Number(num(a[1]))),
            "tick" => {
                let on = host.timer.is_some();
                if let Some(t) = host.timer {
                    manager.timer_tick(&mut host, t);
                }
                extra = Some(format!("timer={}", on as i32));
            }
            "quickmask" => {
                host.document.as_mut().unwrap().quick_mask = a[1] == "1";
                continue;
            }
            "fg" => {
                let v = u32::from_str_radix(&a[1][1..], 16).unwrap();
                host.foreground = Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8);
                continue;
            }
            "selrect" => {
                let doc = host.document.as_mut().unwrap();
                let r = RectI::new(a[1].parse().unwrap(), a[2].parse().unwrap(), a[3].parse().unwrap(), a[4].parse().unwrap());
                let (w, h) = (doc.width(), doc.height());
                doc.set_selection(Some(mask_ops::from_rect(r, w, h)));
                continue;
            }
            "view" => {
                let v = host.view.as_mut().unwrap();
                (v.zoom, v.rotation) = (num(a[1]), num(a[2]));
                v.pan = ScreenPoint::new(num(a[3]), num(a[4]));
            }
            "fit" => host.view.as_mut().unwrap().fit_on_screen(),
            "initial" => host.view.as_mut().unwrap().fit_initial(),
            "fill" => host.view.as_mut().unwrap().fill_screen(),
            "actual" => host.view.as_mut().unwrap().actual_pixels(),
            "zoomstep" => host.view.as_mut().unwrap().zoom_step(a[1] == "1", ScreenPoint::new(num(a[2]), num(a[3]))),
            "zoomat" => host.view.as_mut().unwrap().zoom_at(num(a[1]), ScreenPoint::new(num(a[2]), num(a[3]))),
            "dumpview" => {
                let view = host.view.as_ref().unwrap();
                let mut v = String::new();
                for (x, y) in [(0.0, 0.0), (12.5, 7.25), (view.document_width as f32, view.document_height as f32), (-3.0, 100.0)] {
                    let s = view.doc_to_screen(Point::new(x, y));
                    let back = view.screen_to_doc(s);
                    write!(v, " {},{}>{},{}", d(s.x), d(s.y), bits(back.x), bits(back.y)).unwrap();
                }
                let p = view.screen_to_doc(ScreenPoint::new(100.5, 33.25));
                extra = Some(format!("points{v} screen {},{}", bits(p.x), bits(p.y)));
            }
            "down" | "move" | "up" => {
                let screen = ScreenPoint::new(num(a[1]), num(a[2]));
                let input = ToolInput {
                    doc: host.view.as_ref().unwrap().screen_to_doc(screen),
                    screen,
                    modifiers: mods(a[3]),
                    click_count: a[4].parse().unwrap(),
                    left_button: a[5] == "1",
                    is_pressed: a[0] != "up" && a[5] == "1",
                    ..ToolInput::default()
                };
                // Through the manager, which hands Move's presses on its transform controls to Free Transform and
                // carries out what the tools ask for, as C#'s tools do through `Host.Tools`.
                let t = tool.unwrap();
                match a[0] {
                    "down" => manager.pointer_down_to(&mut host, t, &input),
                    "move" => {
                        manager.with_tool(&mut host, t, |t, h| t.pointer_move(h, &input));
                    }
                    _ => {
                        manager.with_tool(&mut host, t, |t, h| t.pointer_up(h, &input));
                    }
                }
            }
            "key" => {
                let used = manager.with_tool(&mut host, tool.unwrap(), |t, h| t.key_down(h, key(a[1]), mods(a[2]))).unwrap();
                extra = Some(format!("used={}", used as i32));
            }
            "option" => {
                let options = manager.get(tool.unwrap()).unwrap().options(&host);
                let flat = flatten(&options);
                let index: usize = a[2].parse().unwrap();
                assert_eq!(flat[index].0, a[1], "{raw}: control {index} is {}", flat[index].1);
                let value = match a[3] {
                    "click" => flat[index].2.clone().unwrap_or(OptionValue::Click),
                    v => match &v[..2] {
                        "n:" => OptionValue::Number(num(&v[2..])),
                        "b:" => OptionValue::Bool(&v[2..] == "1"),
                        "i:" => OptionValue::Index(v[2..].parse().unwrap()),
                        "t:" => OptionValue::Text(v[2..].to_string()),
                        other => panic!("value {other}"),
                    },
                };
                // A box set to the value it shows reports no change.
                if matches!(value, OptionValue::Click | OptionValue::Selection(_)) || current(&options, a[1]) != Some(value.clone()) {
                    manager.with_tool(&mut host, tool.unwrap(), |t, h| t.set_option(h, a[1], value.clone()));
                    // A box with a slider flyout (a range of at most 5000) moves its slider when the value is more than
                    // 1e-6 from it, and the slider sets the box to `(decimal)Math.Round(v / step) * (decimal)step`: a
                    // second change when that decimal differs from the one typed. `(decimal)step` is the double's exact
                    // value to 28 digits, so for a step that is no short binary fraction (0.05) it always differs
                    // (measured in C#: 2 in steps of 0.05 sets 2 twice, 9.5 in steps of 1 ends as 10).
                    if let (OptionValue::Number(v), Some(ToolOption::Number { min, max, increment, value: shown, .. })) =
                        (&value, options.iter().find(|o| matches!(o, ToolOption::Number { id, .. } if *id == a[1])))
                        && max - min <= 5000.0
                        && (shown.clamp(*min, max.min(min + 5000.0)) - v).abs() > 1e-6
                    {
                        let rounded = (v / increment).round_ties_even() * increment;
                        let exact_step = (increment * 1_048_576.0).fract() == 0.0;
                        if !exact_step || rounded != *v {
                            manager.with_tool(&mut host, tool.unwrap(), |t, h| t.set_option(h, a[1], OptionValue::Number(rounded)));
                        }
                    }
                }
            }
            "options" => {
                let options = manager.get(tool.unwrap()).unwrap().options(&host);
                extra = Some(format!("options {}", flatten(&options).into_iter().map(|(_, t, _)| t).collect::<Vec<_>>().join(" / ")));
            }
            "transform" => {
                let mode = match a[1] {
                    "Free" => TransformMode::Free,
                    "Scale" => TransformMode::Scale,
                    "Rotate" => TransformMode::Rotate,
                    "Skew" => TransformMode::Skew,
                    "Distort" => TransformMode::Distort,
                    "Perspective" => TransformMode::Perspective,
                    other => panic!("mode {other}"),
                };
                extra = Some(format!("began={}", manager.begin_transform(&mut host, mode, None) as i32));
            }
            "flip" => {
                // `SKMatrix.CreateScale(-1, 1, MidX, MidY)`.
                let flip = |b: sharex_photo_editor::Rect| Matrix::new([-1.0, 0.0, b.mid_x() - -b.mid_x(), 0.0, 1.0, b.mid_y() - b.mid_y(), 0.0, 0.0, 1.0]);
                manager.apply_transform(&mut host, &flip, "Flip Horizontal");
            }
            "activate" => {
                manager.select(&mut host, ToolId::parse(a[1]).unwrap());
            }
            "undo" => host.document.as_mut().unwrap().undo(),
            "settings" => {
                let on = a[2] == "1";
                let s = &mut host.settings;
                match a[1] {
                    "autoselect" => s.move_auto_select = on,
                    "groups" => s.move_auto_select_groups = on,
                    "controls" => s.move_show_transform_controls = on,
                    "lockguides" => s.lock_guides = on,
                    "showguides" => s.show_guides = on,
                    other => panic!("setting {other}"),
                }
                continue;
            }
            "lockposition" | "unlockposition" => {
                host.document.as_mut().unwrap().active_mut().unwrap().lock_position = a[0] == "lockposition";
                continue;
            }
            "selectlayers" => {
                // The layers selected in the Layers panel, by their place in all_layers; the last is active.
                let doc = host.document.as_mut().unwrap();
                let ids: Vec<_> = a[1..].iter().map(|i| doc.all_layers()[i.parse::<usize>().unwrap()].id()).collect();
                doc.selected_layer_ids.clear();
                doc.selected_layer_ids.extend(ids.iter().copied());
                doc.active_layer = ids.last().copied();
                continue;
            }
            "group" => {
                // A new group on top holding the layer at that place in all_layers.
                let doc = host.document.as_mut().unwrap();
                let layer = doc.all_layers()[a[1].parse::<usize>().unwrap()].clone();
                let group = Layer::group("Group 1");
                let (root, group_id) = (doc.root().id(), group.id());
                doc.add_to_group(root, group, None);
                doc.add_to_group(group_id, layer, None);
                continue;
            }
            "shapefill" | "shapestroke" => {
                let color = (a[1] != "none").then(|| {
                    let v = u32::from_str_radix(&a[1][1..], 16).unwrap();
                    Color::rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8)
                });
                let mut settings = shape_settings();
                if a[0] == "shapefill" {
                    settings.fill = color;
                } else {
                    settings.stroke = color;
                }
                set_shape_settings(settings);
                continue;
            }
            "dumppath" => {
                let doc = host.document.as_ref().unwrap();
                let active = match doc.active_path {
                    None => "-".to_string(),
                    Some(ActivePath::Work) => "Work".to_string(),
                    Some(ActivePath::Saved(i)) => format!("Saved{i}"),
                };
                let shape = doc.active().and_then(|l| match &l.content {
                    LayerContent::Shape(s) => Some(&s.path),
                    _ => None,
                });
                extra = Some(format!(
                    "paths work={} active={active} saved={} shape={}",
                    describe_path(doc.work_path.as_ref()),
                    doc.paths.len(),
                    describe_path(shape)
                ));
            }
            "dumpcombine" => {
                // The combined path's anchors come from another library than C#'s PathOps, so the area they fill is
                // compared instead, as a mask.
                let doc = host.document.as_ref().unwrap();
                let shape = doc.active().and_then(|l| match &l.content {
                    LayerContent::Shape(s) => Some(&s.path),
                    _ => None,
                });
                let path = doc.active_vector_path().or(shape).or(doc.work_path.as_ref()).unwrap();
                let mask = mask_ops::from_path(path.to_path().as_ref(), path.fill_type, doc.width(), doc.height(), true);
                masks.insert(format!("combine/{n}.{step}"), mask.data().to_vec());
                extra = Some(format!("combine fill={}", path.fill_type.id()));
            }
            // The text box's TextChanged.
            "typetext" => {
                let text = raw[9..].replace("\\n", "\n").replace("\\s", " ");
                let mut editing = host.editing.take().expect("typetext without editing");
                editing.set_text(&mut host, &text);
                host.editing = Some(editing);
            }
            "endtext" => host.end_text_editing(a[1] == "1"),
            "redo" => host.document.as_mut().unwrap().redo(),
            // The Layers panel's Delete Layer (`EditorCommands.DeleteLayers`), which leaves the text box open.
            "deletelayer" => {
                host.document.as_mut().unwrap().delete_layers();
                host.invalidate_canvas(None);
            }
            "push" => host.document.as_mut().unwrap().commit(a[1]),
            "needsfonts" => continue,
            "guide" => {
                host.document.as_mut().unwrap().guides.push(Guide { horizontal: a[1] == "h", position: a[2].parse().unwrap() });
                continue;
            }
            "layer" => {
                // A pattern layer of a size at an offset, added above the active one.
                let doc = host.document.as_mut().unwrap();
                let n: Vec<i32> = a[1..6].iter().map(|v| v.parse().unwrap()).collect();
                let name = format!("Layer {}", doc.all_layers().len());
                doc.add_layer(raster_at(&name, n[0], n[1], n[2], n[3], n[4]), None);
                continue;
            }
            "select" => {
                let doc = host.document.as_mut().unwrap();
                doc.active_layer = Some(doc.all_layers()[a[1].parse::<usize>().unwrap()].id());
                continue;
            }
            "dumpdoc" => {
                let doc = host.document.as_ref().unwrap();
                let slices: Vec<String> = doc
                    .slices
                    .iter()
                    .map(|s| {
                        let b = s.bounds;
                        format!("{},{},{},{},{},{},{}", b.left, b.top, b.right, b.bottom, q(Some(&s.name)), q(Some(&s.url)), s.user_slice as i32)
                    })
                    .collect();
                let guides: Vec<String> = doc.guides.iter().map(|g| format!("{}{}", if g.horizontal { "h" } else { "v" }, bits(g.position))).collect();
                let pending = manager.get(tool.unwrap()).unwrap().has_pending_operation(&host) as i32;
                let active = doc.active().map(|l| l.name.as_str());
                extra = Some(format!(
                    "doc={}x{} pending={pending} slices=[{}] guides=[{}] tree={} active={}",
                    doc.width(),
                    doc.height(),
                    slices.join(";"),
                    guides.join(";"),
                    tree(doc.root()),
                    q(active)
                ));
            }
            "dumptool" => {
                let t = manager.get(tool.unwrap()).unwrap();
                let any = t.as_any();
                extra = Some(if let Some(crop) = any.downcast_ref::<CropTool>() {
                    let (c, s, angle) = crop.crop_box();
                    format!(
                        "crop {} {} {} active={} pending={}",
                        bits_all(&[c.x, c.y]),
                        bits_all(&[s.width, s.height]),
                        bits(angle),
                        crop.is_active() as i32,
                        t.has_pending_operation(&host) as i32
                    )
                } else if let Some(p) = any.downcast_ref::<PerspectiveCropTool>() {
                    let quad = p.quad().map_or("-".to_string(), |q| bits_all(&q.iter().flat_map(|c| [c.x, c.y]).collect::<Vec<_>>()));
                    format!("quad {quad} pending={}", t.has_pending_operation(&host) as i32)
                } else if let Some(r) = any.downcast_ref::<RulerTool>() {
                    let (a, b) = r.line().map_or(("-".to_string(), "-".to_string()), |(a, b)| (bits_all(&[a.x, a.y]), bits_all(&[b.x, b.y])));
                    format!("ruler {a} {b} {} {}", bits(r.angle()), bits(r.length()))
                } else if let Some(s) = any.downcast_ref::<SliceSelectTool>() {
                    format!("selected={}", s.selected(host.document.as_ref().unwrap()).map_or(-1, |i| i as i64))
                } else if let Some(ft) = any.downcast_ref::<TransformTool>() {
                    let (q, r) = (ft.quad(), ft.source());
                    format!(
                        "transform active={} quad={} source={} mode={:?} interpolation={} tool={:?} previous={}",
                        ft.is_active() as i32,
                        q.iter().map(|c| bits_all(&[c.x, c.y])).collect::<Vec<_>>().join(" "),
                        bits_all(&[r.left, r.top, r.right, r.bottom]),
                        ft.forced_mode,
                        ft.interpolation.id(),
                        manager.active_id(),
                        manager.previous().map_or("-".to_string(), |p| format!("{p:?}"))
                    )
                } else if any.downcast_ref::<TypeTool>().is_some() {
                    format!(
                        "type editing={} new={} pending={} tool={:?} selected=[{}] settings={}",
                        host.is_text_editing() as i32,
                        host.editing.as_ref().is_some_and(|e| e.is_new()) as i32,
                        t.has_pending_operation(&host) as i32,
                        manager.active_id(),
                        {
                            let doc = host.document.as_ref().unwrap();
                            doc.all_layers().iter().filter(|l| doc.selected_layer_ids.contains(&l.id())).map(|l| q(Some(&l.name))).collect::<Vec<_>>().join(",")
                        },
                        describe_text(&type_settings())
                    )
                } else if any.downcast_ref::<MoveTool>().is_some() {
                    format!("move tool={:?} previous={}", manager.active_id(), manager.previous().map_or("-".to_string(), |p| format!("{p:?}")))
                } else {
                    panic!("{raw}")
                });
            }
            "answer" => {
                host.prompt = None;
                manager.answer_prompt(&mut host, tool.unwrap(), Some(raw[7..].to_string()));
            }
            "cancel" => {
                host.prompt = None;
                manager.answer_prompt(&mut host, tool.unwrap(), None);
            }
            other => panic!("step {other}"),
        }
        if let Some((t, result)) = host.pending.take() {
            manager.busy_finished(&mut host, t, result);
        }
        // The window keeps the view's copy of the document's size up to date; C#'s view reads the document's.
        if let (Some(doc), Some(view)) = (&host.document, &mut host.view) {
            (view.document_width, view.document_height) = (doc.width(), doc.height());
        }
        let view = host.view.as_ref().unwrap();
        let doc = host.document.as_ref().unwrap();
        let cursor = tool.map_or("-".to_string(), |t| format!("{:?}", manager.get(t).unwrap().cursor()));
        write!(out, "tools {n}.{step} {raw}: cursor={cursor} view={},{},{},{}", d(view.zoom), d(view.rotation), d(view.pan.x), d(view.pan.y)).unwrap();
        step += 1;
        write!(out, " fg={} bg={} status={} msg={}:{}", hex(host.foreground), hex(host.background), q(host.status.as_deref()), host.messages, q(host.last_message.as_deref())).unwrap();
        write!(out, " counts={},{},{},{}", host.canvas, host.overlay, host.panels, host.options).unwrap();
        let samplers: Vec<String> = doc.samplers.iter().map(|s| bits_all(&[s.position.x, s.position.y])).collect();
        write!(out, " samplers=[{}]", samplers.join(";")).unwrap();
        let marks: Vec<String> = doc.counts.iter().map(|c| format!("{},{}", bits_all(&[c.position.x, c.position.y]), c.group)).collect();
        write!(out, " marks=[{}] active={}", marks.join(";"), doc.active_count_group).unwrap();
        let groups: Vec<String> = doc.count_groups.iter().map(|g| format!("{},{},{},{}", q(Some(&g.name)), hex(g.color), bits(g.marker_size), bits(g.label_size))).collect();
        write!(out, " groups=[{}]", groups.join(";")).unwrap();
        let notes: Vec<String> = doc
            .notes
            .iter()
            .map(|o| format!("{},{},{},{}", bits_all(&[o.position.x, o.position.y]), q(Some(&o.author)), q(Some(&o.text)), hex(o.color)))
            .collect();
        write!(out, " notes=[{}]", notes.join(";")).unwrap();
        let history = doc.history();
        write!(out, " history={}:{}:{}", history.entries().len(), history.index(), q(history.current().map(|e| e.name.as_str()))).unwrap();
        let selection = doc.selection().map_or("-".to_string(), |m| hash(m.data()));
        if let Some(m) = doc.selection()
            && selection != last_selection
        {
            masks.insert(format!("tools/{n}.{}", step - 1), m.data().to_vec());
        }
        last_selection = selection.clone();
        write!(out, " sel={selection} busy={}", q(host.busy.as_deref())).unwrap();
        // The active layer's pixels and mask; each one a tool changed is in tools_layers.bin and tools_masks.bin.
        if let Some(layer) = doc.active_layer.and_then(|id| doc.find_layer(id)) {
            let mut id = "-".to_string();
            if let LayerContent::Raster(raster) = &layer.content {
                let pixels = raster.surface.pixmap();
                id = format!("{}@{},{},{}x{}", hash(pixels.data()), raster.offset.x, raster.offset.y, pixels.width(), pixels.height());
                if last_layer.as_ref().is_some_and(|l| *l != id) {
                    layers.insert(format!("layer/{n}.{}", step - 1), pixels.data().to_vec());
                }
                last_layer = Some(id.clone());
            }
            let mask = layer.mask.as_ref().map_or("-".to_string(), |m| hash(m.data()));
            if let Some(m) = &layer.mask
                && mask != last_mask
            {
                masks.insert(format!("lmask/{n}.{}", step - 1), m.data().to_vec());
            }
            last_mask = mask.clone();
            write!(out, " layer={}:{id} lmask={mask} bgl={} layers={}", q(Some(&layer.name)), layer.is_background as i32, doc.root().children().len()).unwrap();
        }
        let prompt = host.prompt.as_ref().map_or("-".to_string(), |p| format!("{},{},{},{}", q(Some(&p.title)), q(Some(&p.label)), q(Some(&p.initial)), p.multiline as i32));
        write!(out, " prompt={prompt}").unwrap();
        if let Some(e) = extra {
            write!(out, " {e}").unwrap();
        }
        out.push('\n');
    }
}

/// A vector path for `dumppath`: its fill type, then each sub-path (c closed, o open) as its anchors' point, in and
/// out handles and smooth flag.
fn describe_path(path: Option<&VectorPath>) -> String {
    let Some(path) = path else { return "-".to_string() };
    let subs: Vec<String> = path
        .sub_paths
        .iter()
        .map(|s| {
            let anchors: Vec<String> = s
                .anchors
                .iter()
                .map(|a| {
                    format!("{},{},{},{}", bits_all(&[a.point.x, a.point.y]), bits_all(&[a.r#in.x, a.r#in.y]), bits_all(&[a.out.x, a.out.y]), a.smooth as i32)
                })
                .collect();
            format!("{}{}", if s.closed { "c" } else { "o" }, anchors.join(";"))
        })
        .collect();
    format!("{}:{}", path.fill_type.id(), subs.join("|"))
}

/// The layer tree for `dumpdoc`: each layer's name and kind, with what the geometry tools change.
fn tree(group: &Layer) -> String {
    format!("[{}]", group.children().iter().map(describe).collect::<Vec<_>>().join(","))
}

fn describe(layer: &Layer) -> String {
    let what = match &layer.content {
        LayerContent::Raster(r) => {
            let p = r.surface.pixmap();
            format!("raster:{}@{},{},{}x{}", hash(p.data()), r.offset.x, r.offset.y, p.width(), p.height())
        }
        LayerContent::Group(g) => {
            let art = g.artboard_bounds.map_or("-".to_string(), |b| format!("{},{},{},{}", b.left, b.top, b.right, b.bottom));
            format!("group:{art}:{}:{:?}:{}", hex(g.artboard_background), layer.blend_mode, tree(layer))
        }
        LayerContent::Shape(sh) => format!(
            "shape:{}:{}:{}:{:?}:{}",
            sh.fill_color.map_or("-".to_string(), hex),
            sh.stroke_color.map_or("-".to_string(), hex),
            bits(sh.stroke_width),
            sh.stroke_alignment,
            describe_path(Some(&sh.path))
        ),
        LayerContent::Frame(f) => {
            let content = f.content.as_ref().map_or("-".to_string(), |c| format!("{}@{}x{}", hash(c.pixmap().data()), c.width(), c.height()));
            let (r, c) = (f.frame, f.content_rect);
            format!("frame:{}:{}:{content}:{}", bits_all(&[r.left, r.top, r.right, r.bottom]), f.ellipse as i32, bits_all(&[c.left, c.top, c.right, c.bottom]))
        }
        LayerContent::Text(t) => format!("text:{}:{}", layer.visible as i32, describe_text(t)),
        _ => layer.kind().id().to_string(),
    };
    format!("{}:{what}", q(Some(&layer.name)))
}

/// A text layer's properties, as C# wrote them to the goldens.
fn describe_text(t: &TextContent) -> String {
    let flags: String = [t.bold, t.italic, t.faux_bold, t.faux_italic, t.underline, t.strikethrough, t.all_caps].iter().map(|&b| if b { '1' } else { '0' }).collect();
    format!(
        "{}:{}:{flags}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        q(Some(&t.text)),
        q(Some(&t.font_family)),
        bits(t.font_size),
        hex(t.color),
        t.alignment.id(),
        t.vertical as i32,
        bits_all(&[t.position.x, t.position.y]),
        bits_all(&[t.box_size.width, t.box_size.height]),
        bits(t.tracking),
        bits(t.leading),
        t.anti_alias.id(),
        t.transform.is_identity() as i32
    )
}

/// A stand-in for a tool not ported yet, with C#'s name, for the manager's cases.
struct StubTool {
    id: ToolId,
    name: &'static str,
}

impl Tool for StubTool {
    fn id(&self) -> ToolId {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
}

/// C#'s tool names, from the `tool` lines.
fn csharp_names(golden: &str) -> Vec<(ToolId, String)> {
    golden
        .lines()
        .filter_map(|l| l.strip_prefix("tool "))
        .map(|l| {
            let (id, rest) = l.split_once(' ').unwrap();
            let name = rest.strip_prefix("name=\"").unwrap().split('"').next().unwrap().to_string();
            (ToolId::parse(id).unwrap(), name)
        })
        .collect()
}

fn run_manager(n: usize, script: &str, names: &[(ToolId, String)], out: &mut String) {
    let mut host = TestHost::new();
    host.document = Some(PhotoDocument::with_options(32, 24, 72.0, false, None));
    host.view = Some(DocumentView::new(32, 24));
    let tools: Vec<Box<dyn Tool>> =
        names.iter().map(|(id, name)| Box::new(StubTool { id: *id, name: Box::leak(name.clone().into_boxed_str()) }) as Box<dyn Tool>).collect();
    let mut manager = ToolManager::with_tools(tools);
    let mut step = 0;
    for raw in script.split(';') {
        let raw = raw.trim();
        let a: Vec<&str> = raw.split(' ').collect();
        match a[0] {
            "select" => {
                manager.select(&mut host, ToolId::parse(a[1]).unwrap());
            }
            "shortcut" => {
                let used = manager.handle_shortcut(&mut host, key(a[1]), mods(a[2]));
                writeln!(out, "manager {n}.{step} {raw}: used={}", used as i32).unwrap();
                step += 1;
            }
            "layout" => {
                let (groups, hidden) = raw[7..].split_once('|').unwrap();
                let toolbar: Vec<Vec<String>> =
                    if groups.trim().is_empty() { Vec::new() } else { groups.trim().split('/').map(|g| g.split(',').map(String::from).collect()).collect() };
                let hidden: Vec<String> = if hidden.trim().is_empty() { Vec::new() } else { hidden.trim().split(',').map(String::from).collect() };
                manager.apply_layout(&toolbar, &hidden);
            }
            "dump" => {
                let groups: Vec<String> = manager
                    .groups()
                    .iter()
                    .map(|g| format!("[{}:{:?}:{}]", q(Some(&g.name)), g.current, g.tools.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(",")))
                    .collect();
                let previous = manager.previous().map_or("-".to_string(), |p| format!("{p:?}"));
                writeln!(out, "manager {n}.{step} dump: active={:?} previous={previous} groups={}", manager.active_id(), groups.join(" ")).unwrap();
                step += 1;
            }
            other => panic!("step {other}"),
        }
    }
}

#[test]
fn tools_match_csharp() {
    let golden = read_text("tools.txt");
    let names = csharp_names(&golden);
    assert_eq!(names.len(), ToolId::ALL.len(), "every tool");
    let mut out = String::new();

    // Names, hints, cursors and shortcuts: the ported tools in full, the shortcuts of every tool.
    let host = TestHost::new();
    let manager = ToolManager::new(&host);
    for (id, name) in &names {
        let line = golden.lines().find(|l| l.starts_with(&format!("tool {id:?} "))).unwrap();
        let key = shortcut(*id).map_or("-".to_string(), |c| c.to_string());
        match manager.get(*id) {
            Some(t) => {
                writeln!(out, "tool {id:?} name={} hint={} cursor={:?} shortcut={key}", q(Some(t.name())), q(Some(t.hint())), t.cursor()).unwrap();
            }
            None => {
                assert!(line.starts_with(&format!("tool {id:?} name={}", q(Some(name)))));
                assert!(line.ends_with(&format!(" shortcut={key}")), "{line}");
                out.push_str(line);
                out.push('\n');
            }
        }
    }

    for (x0, y0, x1, y1) in [(10f32, 10f32, 30f32, 25f32), (30.0, 25.0, 10.0, 10.0), (5.5, 5.0, 5.5, 9.0), (0.0, 0.0, -7.0, 3.0), (1.0, 2.0, 1.0, 2.0)] {
        for (square, center) in [(false, false), (true, false), (false, true), (true, true)] {
            let r = drag_rect(Point::new(x0, y0), Point::new(x1, y1), square, center);
            writeln!(out, "dragrect {} {}{}: {}", bits_all(&[x0, y0, x1, y1]), square as i32, center as i32, bits_all(&[r.left, r.top, r.right, r.bottom])).unwrap();
        }
        let c = constrain_45(Point::new(x0, y0), Point::new(x1, y1));
        writeln!(out, "constrain {}: {}", bits_all(&[x0, y0, x1, y1]), bits_all(&[c.x, c.y])).unwrap();
    }

    let mut masks = HashMap::new();
    let mut layers = HashMap::new();
    for line in read_text("tools_cases.txt").lines() {
        let (head, script) = line.split_once('|').unwrap();
        let (kind, n) = head.split_once(' ').unwrap();
        let n: usize = n.parse().unwrap();
        if kind == "tools" {
            run_tools(n, script, &mut out, &mut masks, &mut layers);
        } else {
            run_manager(n, script, &names, &mut out);
        }
    }

    // The cases that draw text compare only where C#'s font, Segoe UI, is installed (Windows).
    let fonts = sharex_photo_editor::font::Font::family_exists("Segoe UI");
    let skipped: Vec<usize> = if fonts {
        Vec::new()
    } else {
        read_text("tools_cases.txt").lines().filter(|l| l.starts_with("tools ") && l.contains("needsfonts;")).map(|l| l[6..l.find('|').unwrap()].parse().unwrap()).collect()
    };
    if !skipped.is_empty() {
        println!("Segoe UI is not installed: skipping the text cases {skipped:?}");
    }
    let skip = |name: &str| {
        let n = name.split(['/', ' ']).nth(1).and_then(|s| s.split('.').next()).and_then(|s| s.parse::<usize>().ok());
        n.is_some_and(|n| skipped.contains(&n)) && (name.starts_with("tools") || name.starts_with("lmask/"))
    };
    masks.retain(|name, _| !skip(name));
    // The selections: exact, but for the gradients written into masks.
    let goldens: Vec<_> = read_pixels("tools_masks.bin").into_iter().filter(|(name, _)| !skip(name)).collect();
    let mut report = String::new();
    let mut close_masks = std::collections::HashSet::new();
    for (name, g) in &goldens {
        let actual = masks.get(name).unwrap_or_else(|| panic!("no Rust selection at {name}"));
        let diff = diff(actual, &g.rgba);
        if diff.max == 0 {
            continue;
        }
        writeln!(report, "{name}: max {} in {} values", diff.max, diff.channels).unwrap();
        let (max, count) = mask_tolerance(name);
        assert!(diff.max <= max && diff.channels <= count, "{name}: max {} in {} values, allowed {max} in {count}", diff.max, diff.channels);
        close_masks.insert(name.clone());
    }
    assert_eq!(goldens.len(), masks.len(), "selections");
    // The layers the tools changed: exact, or within the gradients' tolerance.
    let layer_goldens = read_pixels("tools_layers.bin");
    for (name, g) in &layer_goldens {
        let actual = layers.get(name).unwrap_or_else(|| panic!("no Rust layer at {name}"));
        let diff = diff(actual, &g.rgba);
        if diff.max == 0 {
            continue;
        }
        writeln!(report, "{name}: max {} in {} values", diff.max, diff.channels).unwrap();
        let (max, count) = layer_tolerance(name);
        assert!(diff.max <= max && diff.channels <= count, "{name}: max {} in {} values, allowed {max} in {count}", diff.max, diff.channels);
        close_masks.insert(name.clone());
    }
    assert_eq!(layer_goldens.len(), layers.len(), "layers");
    println!("tools_masks.bin: {} of {} exact
{report}", goldens.len() - close_masks.len(), goldens.len());

    let (actual, expected): (Vec<&str>, Vec<&str>) = (out.lines().collect(), golden.lines().collect());
    let mut inexact = 0;
    let (actual, expected): (Vec<&str>, Vec<&str>) = (actual.into_iter().filter(|l| !skip(l)).collect(), expected.into_iter().filter(|l| !skip(l)).collect());
    for (a, e) in actual.iter().zip(&expected) {
        if a == e || same_but_selection(a, e) {
            continue;
        }
        // Windows is bit-exact. Elsewhere the C library's sin, cos and atan2 can round a view's matrix a bit apart,
        // which moves points by far less than a pixel.
        assert!(!cfg!(windows) && close(a, e), "
  left: {a}
 right: {e}");
        inexact += 1;
    }
    println!("{inexact} lines within rounding of C#");
    assert_eq!(actual.len(), expected.len());
}

/// The text with its `f`/`d` hex floats taken out, and their values.
fn floats(line: &str) -> (String, Vec<f64>) {
    let (mut skeleton, mut values, mut rest) = (String::new(), Vec::new(), line);
    while let Some(i) = rest.find(['f', 'd']) {
        let (kind, after) = (rest.as_bytes()[i], &rest[i + 1..]);
        let n = if kind == b'f' { 8 } else { 16 };
        let hex = after.get(..n).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        let boundary = after.as_bytes().get(n).is_none_or(|b| !b.is_ascii_alphanumeric()) && (i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric());
        match hex {
            Some(h) if boundary => {
                skeleton.push_str(&rest[..i]);
                skeleton.push('#');
                let bits = u64::from_str_radix(h, 16).unwrap();
                values.push(if kind == b'f' { f32::from_bits(bits as u32) as f64 } else { f64::from_bits(bits) });
                rest = &after[n..];
            }
            _ => {
                skeleton.push_str(&rest[..=i]);
                rest = after;
            }
        }
    }
    skeleton.push_str(rest);
    (skeleton, values)
}

/// The same apart from floats within 1e-9 of each other, or 1e-6 relative.
fn close(a: &str, e: &str) -> bool {
    let ((sa, va), (se, ve)) = (floats(a), floats(e));
    sa == se && va.len() == ve.len() && va.iter().zip(&ve).all(|(x, y)| (x - y).abs() <= 1e-9 || (x - y).abs() <= 1e-6 * y.abs())
}

/// What the tools draw over the canvas.
#[test]
fn overlays() {
    let mut host = TestHost::new();
    host.document = Some(PhotoDocument::with_options(32, 24, 72.0, false, None));
    let mut view = DocumentView::new(32, 24);
    view.zoom = 4.0;
    host.view = Some(view);
    let mut manager = ToolManager::new(&host);

    // The Zoom tool's rectangle, with scrubby zoom off: four light lines.
    let zoom = manager.get_as_mut::<ZoomTool>().unwrap();
    zoom.scrubby_zoom = false;
    let press = ToolInput { screen: ScreenPoint::new(300.0, 200.0), left_button: true, ..ToolInput::default() };
    zoom.pointer_down(&mut host, &press);
    zoom.pointer_move(&mut host, &ToolInput { screen: ScreenPoint::new(420.0, 290.0), ..press });
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    manager.get(ToolId::Zoom).unwrap().draw_overlay(&host, &mut overlay);
    assert_eq!(overlay.items.len(), 4);
    assert!(overlay.items.iter().all(|i| matches!(i, OverlayItem::Line { pen: OverlayPen::Light, .. })));
    let OverlayItem::Line { from, .. } = &overlay.items[0] else { unreachable!() };
    assert!((from.x - 300.0).abs() < 1e-3 && (from.y - 200.0).abs() < 1e-3, "{from:?}");

    // The Eyedropper's ring while dragging: a grey band and two 41-point half rings.
    let eyedropper = manager.get_mut(ToolId::Eyedropper).unwrap();
    let doc_point = view.screen_to_doc(ScreenPoint::new(400.0, 300.0));
    eyedropper.pointer_down(&mut host, &ToolInput { doc: doc_point, screen: ScreenPoint::new(400.0, 300.0), left_button: true, ..ToolInput::default() });
    let mut overlay = Overlay::new(&view);
    manager.get(ToolId::Eyedropper).unwrap().draw_overlay(&host, &mut overlay);
    assert_eq!(overlay.items.len(), 3);
    assert!(matches!(overlay.items[0], OverlayItem::Ring { radius: 46.0, width: 22.0, .. }));
    let OverlayItem::Polyline { points, width, color } = &overlay.items[2] else { panic!() };
    // The bottom half is the colour being replaced, read after the pick, as C# reads it.
    let f = host.foreground;
    assert_eq!((points.len(), *width, *color), (41, 18.0, Color::rgb(f.r, f.g, f.b)));
}

/// The largest level difference and the number of differing values allowed in a selection, as measured. Path
/// selections (ellipses, lassos) go through Skia's own scan converters and are exact; a gradient written into the
/// quick mask or a layer mask is not (see `layer_tolerance`).
fn mask_tolerance(name: &str) -> (u8, usize) {
    if in_gradient_scenario(name) {
        return (2, 200);
    }
    // A second Combine over an Exclude result whose hole touches its outline at two points: C#'s PathOps keeps the hole
    // as a contour, which the Combine fills back in; linesweeper splits it into two notched contours. A deliberate
    // difference (#869). Measured: the 16 pixels of the hole.
    if name.starts_with("combine/") && name.ends_with(".21") && in_scenario_with(name, "option exclude 3 click; dumpcombine; option combine 0 click; dumpcombine") {
        return (255, 16);
    }
    (0, 0)
}

/// Whether a golden comes from a Gradient tool scenario.
fn in_gradient_scenario(name: &str) -> bool {
    in_scenario_with(name, "tool Gradient;")
}

fn in_scenario_with(name: &str, step: &str) -> bool {
    let n: usize = name.split('/').nth(1).and_then(|s| s.split('.').next()).and_then(|s| s.parse().ok()).unwrap();
    read_text("tools_cases.txt").lines().any(|l| l.starts_with(&format!("tools {n}|")) && l.contains(step))
}

/// The largest level difference and the number of differing values allowed in a layer a tool changed, as measured:
/// - C# dithers Skia's gradient shaders and tiny-skia draws the radial ones, so gradients land a level apart here
///   and there.
///
/// The rest is exact.
fn layer_tolerance(name: &str) -> (u8, usize) {
    if in_gradient_scenario(name) {
        (1, 400)
    } else if in_scenario_with(name, "tool Ellipse; option mode 0 i:2;") {
        // The shape tools' Pixels mode fills the shape's path: an ellipse's antialiased edge is tiny-skia's, not
        // Skia's (#765). Measured: 62 values up to 48 levels apart. The rectangle is exact.
        (56, 80)
    } else {
        (0, 0)
    }
}

/// The same lines apart from the selection's hash (its mask is compared on its own).
fn same_but_selection(a: &str, e: &str) -> bool {
    let strip = |l: &str| {
        let mut l = l.to_string();
        for key in [" sel=", " lmask=", ":"] {
            let mut from = 0;
            while let Some(found) = l[from..].find(key) {
                let i = from + found + key.len();
                let hex = l.get(i..i + 16).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
                if hex.is_some() && (key != ":" || l[i + 16..].starts_with('@')) {
                    l.replace_range(i..i + 16, "#");
                }
                from = i;
            }
        }
        l
    };
    strip(a) == strip(e)
}

/// The Art History Brush paints from the history source. Its strokes are random, in C# too, so only that it paints
/// is checked.
#[test]
fn the_art_history_brush_paints_from_the_source() {
    let mut host = TestHost::new();
    let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
    let root = doc.root().id();
    let layer = raster_at("Base", 0, 32, 24, 0, 0);
    let id = layer.id();
    doc.add_to_group(root, layer, None);
    doc.active_layer = Some(id);
    doc.init_history("Open");
    host.document = Some(doc);
    host.view = Some(DocumentView::new(32, 24));
    let before = hash(host.document.as_ref().unwrap().find_layer(id).map(|l| match &l.content {
        LayerContent::Raster(r) => r.surface.pixmap().data().to_vec(),
        _ => Vec::new(),
    }).unwrap().as_slice());
    // Paint the layer white, then paint the source back in with the art brush.
    let mut manager = ToolManager::new(&host);
    host.foreground = Color::WHITE;
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let brush = manager.get_mut(ToolId::Brush).unwrap();
    brush.set_option(&mut host, "brushsize", OptionValue::Number(60.0));
    brush.pointer_down(&mut host, &at(16.0, 12.0));
    brush.pointer_up(&mut host, &at(16.0, 12.0));
    let pixels = |host: &TestHost| match &host.document.as_ref().unwrap().find_layer(id).unwrap().content {
        LayerContent::Raster(r) => r.surface.pixmap().data().to_vec(),
        _ => Vec::new(),
    };
    let white = pixels(&host);
    assert_ne!(hash(&white), before);
    let art = manager.get_mut(ToolId::ArtHistoryBrush).unwrap();
    art.pointer_down(&mut host, &at(16.0, 12.0));
    for i in 0..10 {
        art.pointer_move(&mut host, &at(10.0 + i as f32 * 2.0, 12.0));
    }
    art.pointer_up(&mut host, &at(30.0, 12.0));
    assert_ne!(pixels(&host), white, "the art brush painted");
    assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Art History Brush");
}

/// Painting the quick mask paints the selection in place: a stroke that paints nothing, off the canvas, leaves it.
#[test]
fn a_stroke_off_the_canvas_keeps_the_quick_mask() {
    let mut host = TestHost::new();
    let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
    let root = doc.root().id();
    let layer = raster_at("Base", 0, 32, 24, 0, 0);
    let id = layer.id();
    doc.add_to_group(root, layer, None);
    doc.active_layer = Some(id);
    doc.init_history("Open");
    doc.set_selection(Some(mask_ops::from_rect(RectI::new(4, 4, 20, 20), 32, 24)));
    doc.quick_mask = true;
    host.document = Some(doc);
    host.view = Some(DocumentView::new(32, 24));
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let brush = manager.get_mut(ToolId::Brush).unwrap();
    brush.set_option(&mut host, "brushsize", OptionValue::Number(4.0));
    brush.pointer_down(&mut host, &at(-50.0, -50.0));
    brush.pointer_move(&mut host, &at(-60.0, -50.0));
    brush.pointer_up(&mut host, &at(-60.0, -50.0));
    let selection = host.document.as_ref().unwrap().selection().expect("the quick mask is still there");
    assert_eq!(selection.bounds(), RectI::new(4, 4, 20, 20));
}

/// An undo while a healing stroke is held puts other pixels back; letting go then must leave them as the undo left
/// them, with no new history entry (C#'s stroke worked on the surface the undo took out).
#[test]
fn an_undo_during_a_healing_stroke_drops_it() {
    for tool in [ToolId::Remove, ToolId::SpotHealingBrush, ToolId::HealingBrush] {
        let mut host = TestHost::new();
        let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
        let root = doc.root().id();
        let layer = raster_at("Base", 0, 32, 24, 0, 0);
        let id = layer.id();
        doc.add_to_group(root, layer, None);
        doc.active_layer = Some(id);
        doc.init_history("Open");
        host.document = Some(doc);
        host.view = Some(DocumentView::new(32, 24));
        let pixels = |host: &TestHost| match &host.document.as_ref().unwrap().find_layer(id).unwrap().content {
            LayerContent::Raster(r) => r.surface.pixmap().data().to_vec(),
            _ => Vec::new(),
        };
        let opened = pixels(&host);
        let mut manager = ToolManager::new(&host);
        let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
        host.foreground = Color::WHITE;
        let brush = manager.get_mut(ToolId::Brush).unwrap();
        brush.pointer_down(&mut host, &at(16.0, 12.0));
        brush.pointer_up(&mut host, &at(16.0, 12.0));
        assert_ne!(pixels(&host), opened);
        let healing = manager.get_mut(tool).unwrap();
        if tool == ToolId::HealingBrush {
            let alt = ToolInput { modifiers: Modifiers { alt: true, ..Modifiers::default() }, ..at(4.0, 4.0) };
            healing.pointer_down(&mut host, &alt);
            healing.pointer_up(&mut host, &alt);
        }
        healing.pointer_down(&mut host, &at(16.0, 12.0));
        healing.pointer_move(&mut host, &at(20.0, 12.0));
        host.document.as_mut().unwrap().undo();
        assert_eq!(pixels(&host), opened, "{tool:?}: the undo put the opened pixels back");
        healing.pointer_up(&mut host, &at(20.0, 12.0));
        if let Some((t, result)) = host.pending.take() {
            manager.busy_finished(&mut host, t, result);
        }
        assert_eq!(pixels(&host), opened, "{tool:?}: letting go left the undone pixels");
        assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Open", "{tool:?}");
    }
}

/// A snapshot taken while a stroke is held changes no pixels, so the stroke goes on and is recorded.
#[test]
fn a_snapshot_during_a_stroke_keeps_it() {
    let mut host = TestHost::new();
    let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
    let root = doc.root().id();
    let layer = raster_at("Base", 0, 32, 24, 0, 0);
    let id = layer.id();
    doc.add_to_group(root, layer, None);
    doc.active_layer = Some(id);
    doc.init_history("Open");
    host.document = Some(doc);
    host.view = Some(DocumentView::new(32, 24));
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let remove = manager.get_mut(ToolId::Remove).unwrap();
    remove.pointer_down(&mut host, &at(16.0, 12.0));
    host.document.as_mut().unwrap().create_snapshot(None);
    remove.pointer_move(&mut host, &at(20.0, 12.0));
    remove.pointer_up(&mut host, &at(20.0, 12.0));
    if let Some((t, result)) = host.pending.take() {
        manager.busy_finished(&mut host, t, result);
    }
    assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Remove");
}

/// The quick mask is the stroke's own copy, in C# too: after an undo the stroke goes on painting it and shows it as
/// the selection.
#[test]
fn a_quick_mask_stroke_goes_on_after_an_undo() {
    let mut host = TestHost::new();
    let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
    let root = doc.root().id();
    let layer = raster_at("Base", 0, 32, 24, 0, 0);
    let id = layer.id();
    doc.add_to_group(root, layer, None);
    doc.active_layer = Some(id);
    doc.init_history("Open");
    doc.set_selection(Some(mask_ops::from_rect(RectI::new(0, 0, 8, 8), 32, 24)));
    doc.commit("Select");
    doc.quick_mask = true;
    host.document = Some(doc);
    host.view = Some(DocumentView::new(32, 24));
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let brush = manager.get_mut(ToolId::Brush).unwrap();
    host.foreground = Color::WHITE;
    brush.set_option(&mut host, "brushsize", OptionValue::Number(4.0));
    brush.pointer_down(&mut host, &at(20.0, 12.0));
    host.document.as_mut().unwrap().undo();
    brush.pointer_move(&mut host, &at(24.0, 12.0));
    brush.pointer_up(&mut host, &at(24.0, 12.0));
    let doc = host.document.as_ref().unwrap();
    assert!(doc.selection().is_some(), "the stroke's mask is shown");
    assert_eq!(doc.selection_at(2, 2), 1.0, "the box from before the undo is in it");
    assert!(doc.selection_at(22, 12) > 0.5, "and the stroke: {}", doc.selection_at(22, 12));
}

fn one_layer_host() -> TestHost {
    let mut host = TestHost::new();
    let mut doc = PhotoDocument::with_options(32, 24, 72.0, false, None);
    let root = doc.root().id();
    let layer = raster_at("Base", 0, 32, 24, 0, 0);
    let id = layer.id();
    doc.add_to_group(root, layer, None);
    doc.active_layer = Some(id);
    doc.init_history("Open");
    host.document = Some(doc);
    host.view = Some(DocumentView::new(32, 24));
    host
}

/// A new layer tree (Flatten Image) leaves the channels, so a stroke on an alpha channel goes on.
#[test]
fn a_channel_stroke_goes_on_over_a_new_layer_tree() {
    let mut host = one_layer_host();
    let doc = host.document.as_mut().unwrap();
    doc.channels.push(AlphaChannel { name: "Alpha 1".into(), mask: mask_sized(1, 32, 24), visible: false });
    doc.active_channel = Some(0);
    let before = doc.channels[0].mask.as_data().data().to_vec();
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    host.foreground = Color::WHITE;
    let brush = manager.get_mut(ToolId::Brush).unwrap();
    brush.pointer_down(&mut host, &at(8.0, 12.0));
    let doc = host.document.as_mut().unwrap();
    let root = doc.root().clone();
    doc.replace_root(root);
    brush.pointer_move(&mut host, &at(24.0, 12.0));
    brush.pointer_up(&mut host, &at(24.0, 12.0));
    let doc = host.document.as_ref().unwrap();
    assert_ne!(doc.channels[0].mask.as_data().data(), before.as_slice(), "the stroke painted the channel");
    assert_eq!(doc.history().current().unwrap().name, "Brush");
}

/// With no patterns at all the Pattern Stamp paints nothing (C#'s window always has its defaults).
#[test]
fn the_pattern_stamp_needs_a_pattern() {
    let mut host = one_layer_host();
    host.patterns.clear();
    host.pattern = None;
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let stamp = manager.get_mut(ToolId::PatternStamp).unwrap();
    stamp.pointer_down(&mut host, &at(16.0, 12.0));
    stamp.pointer_up(&mut host, &at(16.0, 12.0));
    assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Open");
}

/// Straighten Layer and Place Image... are the window's commands (C#'s tools call `EditorCommands` on the window, so
/// the parity harness can't run them): the tools ask for them with the C# arguments.
#[test]
fn the_ruler_and_frame_run_the_window_commands() {
    let mut host = one_layer_host();
    host.view = Some(DocumentView::new(32, 24));
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let ruler = manager.get_mut(ToolId::Ruler).unwrap();
    ruler.pointer_down(&mut host, &at(2.0, 20.0));
    ruler.pointer_move(&mut host, &at(30.0, 4.0));
    ruler.pointer_up(&mut host, &at(30.0, 4.0));
    let angle = ruler.as_any().downcast_ref::<RulerTool>().unwrap().angle();
    ruler.set_option(&mut host, "straighten", OptionValue::Click);
    // 29.7 degrees counter-clockwise levels by turning the layer back the same, as C#'s `RotateCanvasOrLayer`.
    assert_eq!(host.commands, vec![EditorCommand::RotateCanvasOrLayer { degrees: angle, canvas: false }]);
    assert!(ruler.as_any().downcast_ref::<RulerTool>().unwrap().line().is_none(), "the line is cleared");
    // A steep line levels to the vertical; a background layer rotates the canvas.
    host.document.as_mut().unwrap().active_mut().unwrap().is_background = true;
    ruler.pointer_down(&mut host, &at(10.0, 2.0));
    ruler.pointer_move(&mut host, &at(12.0, 22.0));
    ruler.pointer_up(&mut host, &at(12.0, 22.0));
    let angle = ruler.as_any().downcast_ref::<RulerTool>().unwrap().angle();
    ruler.set_option(&mut host, "straighten", OptionValue::Click);
    assert_eq!(host.commands[1], EditorCommand::RotateCanvasOrLayer { degrees: angle + 90.0, canvas: true });
    // Too short to measure: nothing.
    ruler.pointer_down(&mut host, &at(5.0, 5.0));
    ruler.pointer_up(&mut host, &at(5.0, 5.0));
    ruler.set_option(&mut host, "straighten", OptionValue::Click);
    assert_eq!(host.commands.len(), 2);
    manager.get_mut(ToolId::Frame).unwrap().set_option(&mut host, "place", OptionValue::Click);
    assert_eq!(host.commands[2], EditorCommand::PlaceIntoFrame);
}

/// The Crop tool's overlay: the shade outside the box (even-odd, black at 140), the box, the thirds and its eight
/// handles.
#[test]
fn the_crop_overlay_shades_outside_the_box() {
    let mut host = one_layer_host();
    let mut view = DocumentView::new(32, 24);
    (view.viewport_width, view.viewport_height) = (320.0, 240.0);
    view.zoom = 4.0;
    host.view = Some(view);
    let mut manager = ToolManager::new(&host);
    let crop = manager.get_mut(ToolId::Crop).unwrap();
    crop.activate(&mut host);
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    crop.draw_overlay(&host, &mut overlay);
    let OverlayItem::Area { figures, color } = &overlay.items[0] else { panic!("{:?}", overlay.items[0]) };
    assert_eq!(*color, Color::rgba(0, 0, 0, 140));
    assert_eq!(figures.len(), 2);
    assert_eq!((figures[0][0].x, figures[0][0].y), (96.0, 72.0));
    let lines = |pen: OverlayPen| overlay.items.iter().filter(|i| matches!(i, OverlayItem::Line { pen: p, .. } if *p == pen)).count();
    assert_eq!(lines(OverlayPen::White), 4);
    assert_eq!(lines(OverlayPen::Solid { color: Color::rgba(255, 255, 255, 150), width: 0.75 }), 4);
    assert_eq!(overlay.items.iter().filter(|i| matches!(i, OverlayItem::Handle { size: 7.0, filled: false, .. })).count(), 8);
}

/// A slice list replaced without an undo (Slices from Guides here) drops Slice Select's slice, so Delete can't
/// remove another one.
#[test]
fn slice_select_lets_go_of_a_replaced_slice() {
    let mut host = one_layer_host();
    let mut manager = ToolManager::new(&host);
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), left_button: true, ..ToolInput::default() };
    let slice = manager.get_mut(ToolId::Slice).unwrap();
    for (a, b) in [((2.0, 2.0), (10.0, 10.0)), ((12.0, 2.0), (20.0, 10.0))] {
        slice.pointer_down(&mut host, &at(a.0, a.1));
        slice.pointer_move(&mut host, &at(b.0, b.1));
        slice.pointer_up(&mut host, &at(b.0, b.1));
    }
    let select = manager.get_mut(ToolId::SliceSelect).unwrap();
    select.pointer_down(&mut host, &at(15.0, 5.0));
    select.pointer_up(&mut host, &at(15.0, 5.0));
    let selected = |m: &ToolManager, h: &TestHost| m.get_as::<SliceSelectTool>().unwrap().selected(h.document.as_ref().unwrap());
    assert_eq!(selected(&manager, &host), Some(1));
    // A canvas change that only moves the slices keeps it, as C#'s offsets the slice it holds.
    let doc = host.document.as_mut().unwrap();
    sharex_photo_editor::transforms::canvas_size(doc, 40, 30, sharex_photo_editor::transforms::CanvasAnchor::Center, Color::WHITE);
    assert_eq!(doc.slices[1].bounds.left, 16, "moved");
    assert_eq!(selected(&manager, &host), Some(1));
    host.document.as_mut().unwrap().guides.push(Guide { horizontal: false, position: 16.0 });
    manager.get_mut(ToolId::Slice).unwrap().set_option(&mut host, "fromguides", OptionValue::Click);
    assert_eq!(selected(&manager, &host), None);
    assert!(!manager.get_mut(ToolId::SliceSelect).unwrap().key_down(&mut host, Key::Delete, Modifiers::default()));
    assert_eq!(host.document.as_ref().unwrap().slices.len(), 2);
}

/// The Move tool's align buttons are the window's Layer > Align (C#'s `EditorCommands.AlignLayers`, which the
/// harness can't run); its overlay is the transform controls, and Free Transform's the box, handles and center.
#[test]
fn move_aligns_through_the_window_and_draws_its_controls() {
    let mut host = one_layer_host();
    let mut view = DocumentView::new(32, 24);
    (view.viewport_width, view.viewport_height, view.zoom) = (320.0, 240.0, 4.0);
    host.view = Some(view);
    let mut manager = ToolManager::new(&host);
    assert_eq!(manager.active_id(), ToolId::Move);
    for (i, alignment) in [LayerAlignment::Left, LayerAlignment::HorizontalCenter, LayerAlignment::Right, LayerAlignment::Top, LayerAlignment::VerticalCenter, LayerAlignment::Bottom]
        .into_iter()
        .enumerate()
    {
        let options = manager.active().options(&host);
        let ToolOption::IconButton { id, .. } = options[4 + i] else { panic!("{:?}", options[4 + i]) };
        manager.set_option(&mut host, id, OptionValue::Click);
        assert_eq!(host.commands.last(), Some(&EditorCommand::AlignLayers(alignment)));
    }
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    manager.active().draw_overlay(&host, &mut overlay);
    assert_eq!(overlay.items.iter().filter(|i| matches!(i, OverlayItem::Line { pen: OverlayPen::Accent, .. })).count(), 4);
    assert_eq!(overlay.items.iter().filter(|i| matches!(i, OverlayItem::Handle { .. })).count(), 8);
    assert!(manager.begin_transform(&mut host, TransformMode::Free, None));
    assert_eq!(manager.active_id(), ToolId::FreeTransform);
    let mut overlay = Overlay::new(&view);
    manager.active().draw_overlay(&host, &mut overlay);
    assert_eq!(overlay.items.iter().filter(|i| matches!(i, OverlayItem::Handle { .. })).count(), 8);
    assert!(matches!(overlay.items.last(), Some(OverlayItem::Circle { radius: 4.0, pen: OverlayPen::White, fill: None, .. })));
    // Choosing another tool commits and leaves that tool active, Move as the previous one (C#'s nested select).
    manager.select(&mut host, ToolId::Brush);
    assert_eq!((manager.active_id(), manager.previous()), (ToolId::Brush, Some(ToolId::Move)));
    assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Free Transform");
}

/// After an undo the window abandons a Free Transform session through the manager: the document stays as the undo
/// left it and the tool the session came from is active again, so the next press reaches it. An undo during a Move
/// drag leaves the restored layers where the undo put them.
#[test]
fn an_undo_abandons_a_transform_and_stops_a_move() {
    let mut host = one_layer_host();
    let mut view = DocumentView::new(32, 24);
    (view.viewport_width, view.viewport_height, view.zoom) = (320.0, 240.0, 4.0);
    host.view = Some(view);
    let mut manager = ToolManager::new(&host);
    // The view centres the document: (0, 0) is at (96, 72) on the screen.
    let at = |x: f32, y: f32| ToolInput {
        doc: Point::new(x, y),
        screen: ScreenPoint::new(96.0 + 4.0 * x as f64, 72.0 + 4.0 * y as f64),
        left_button: true,
        ..ToolInput::default()
    };
    let offset = |h: &TestHost| h.document.as_ref().unwrap().active().unwrap().as_raster().unwrap().offset;
    manager.key_down(&mut host, Key::Right, Modifiers::default());
    assert!(manager.begin_transform(&mut host, TransformMode::Free, None));
    manager.key_down(&mut host, Key::Down, Modifiers::default());
    host.document.as_mut().unwrap().undo();
    manager.abandon_transform(&mut host);
    assert_eq!(manager.active_id(), ToolId::Move);
    assert_eq!(offset(&host), PointI::new(0, 0), "as the undo left it");
    // A Move drag that an undo interrupts.
    manager.key_down(&mut host, Key::Right, Modifiers::default());
    manager.pointer_down(&mut host, &at(10.0, 10.0));
    manager.pointer_move(&mut host, &at(14.0, 10.0));
    assert_eq!(offset(&host), PointI::new(5, 0));
    host.document.as_mut().unwrap().undo();
    manager.pointer_move(&mut host, &at(18.0, 10.0));
    manager.pointer_up(&mut host, &at(18.0, 10.0));
    assert_eq!(offset(&host), PointI::new(0, 0));
    // C# still records the move it made on the layers the undo replaced.
    assert_eq!(host.document.as_ref().unwrap().history().current().unwrap().name, "Move");
    // An undo that takes away the guide being dragged ends the drag.
    let doc = host.document.as_mut().unwrap();
    doc.guides.push(Guide { horizontal: false, position: 10.0 });
    manager.pointer_down(&mut host, &at(10.0, 5.0));
    host.document.as_mut().unwrap().guides.clear();
    manager.pointer_move(&mut host, &at(12.0, 5.0));
    manager.pointer_up(&mut host, &at(12.0, 5.0));
    assert!(host.document.as_ref().unwrap().guides.is_empty());
}

/// The Make buttons are the window's commands (C#'s `EditorCommands.PathTo...`, which the harness can't run). The
/// path overlay draws the path's segments, and an undo under a pen stroke leaves the pen nothing stale to write to.
#[test]
fn the_path_tools_make_through_the_window_and_survive_an_undo() {
    let mut host = one_layer_host();
    let mut view = DocumentView::new(32, 24);
    (view.viewport_width, view.viewport_height, view.zoom) = (320.0, 240.0, 4.0);
    host.view = Some(view);
    let mut manager = ToolManager::new(&host);
    manager.select(&mut host, ToolId::Pen);
    for (id, command) in [("makeselection", EditorCommand::PathToSelection), ("makemask", EditorCommand::PathToVectorMask), ("makeshape", EditorCommand::PathToShape)] {
        manager.set_option(&mut host, id, OptionValue::Click);
        assert_eq!(host.commands.last(), Some(&command));
    }
    let at = |x: f32, y: f32| ToolInput { doc: Point::new(x, y), screen: ScreenPoint::new(96.0 + 4.0 * x as f64, 72.0 + 4.0 * y as f64), left_button: true, is_pressed: true, ..ToolInput::default() };
    manager.pointer_down(&mut host, &at(4.0, 4.0));
    manager.pointer_up(&mut host, &at(4.0, 4.0));
    manager.pointer_down(&mut host, &at(12.0, 4.0));
    manager.pointer_move(&mut host, &at(14.0, 8.0));
    manager.pointer_up(&mut host, &at(14.0, 8.0));
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    manager.active().draw_overlay(&host, &mut overlay);
    let Some(OverlayItem::Path { figures, pen: OverlayPen::Accent, fill: None }) = overlay.items.first() else { panic!("{:?}", overlay.items.first()) };
    assert_eq!(figures.len(), 1);
    assert!(matches!(figures[0].segments[..], [ScreenSegment::Cubic(..)]), "a smooth anchor makes a curve");
    // Undo the whole path, then go on with the stroke: the pen starts again rather than writing to what is gone.
    while host.document.as_ref().unwrap().history().can_undo() {
        host.document.as_mut().unwrap().undo();
    }
    manager.pointer_down(&mut host, &at(20.0, 10.0));
    manager.pointer_move(&mut host, &at(22.0, 12.0));
    manager.pointer_up(&mut host, &at(22.0, 12.0));
    manager.commit(&mut host);
}

fn path_host() -> TestHost {
    let mut host = one_layer_host();
    let mut view = DocumentView::new(32, 24);
    (view.viewport_width, view.viewport_height, view.zoom) = (320.0, 240.0, 4.0);
    host.view = Some(view);
    host
}

fn corner_path(points: &[(f32, f32)], closed: bool) -> SubPath {
    SubPath::new(points.iter().map(|&(x, y)| PathAnchor::corner(Point::new(x, y))).collect(), closed)
}

fn screen_at(x: f32, y: f32) -> ToolInput {
    ToolInput { doc: Point::new(x, y), screen: ScreenPoint::new(96.0 + 4.0 * x as f64, 72.0 + 4.0 * y as f64), left_button: true, is_pressed: true, ..ToolInput::default() }
}

/// Combine closes an open sub-path with a straight edge, as Skia fills it, not with a curve through its end handles.
#[test]
fn combine_closes_an_open_curve_with_a_line() {
    let mut host = path_host();
    let doc = host.document.as_mut().unwrap();
    let curve = SubPath::new(vec![
            PathAnchor::new(Point::new(10.0, 10.0), Point::new(6.0, 20.0), Point::new(14.0, 20.0), true),
            PathAnchor::new(Point::new(26.0, 10.0), Point::new(22.0, 20.0), Point::new(30.0, 20.0), true),
        ], false);
    doc.work_path = Some(VectorPath { sub_paths: vec![curve, corner_path(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)], true)], ..VectorPath::default() });
    doc.active_path = Some(ActivePath::Work);
    let mut manager = ToolManager::new(&host);
    manager.select(&mut host, ToolId::PathSelection);
    manager.set_option(&mut host, "combine", OptionValue::Click);
    let doc = host.document.as_ref().unwrap();
    let path = doc.work_path.as_ref().unwrap();
    assert!(path.contains(Point::new(18.0, 14.0)), "between the curve and the closing line");
    assert!(!path.contains(Point::new(28.0, 16.0)), "no lobe through the end handles");
}

/// Direct Selection keeps its anchor when another tool deletes one before it, as C# keeps the anchor object; and it
/// doesn't reach into another document the window shows, nor show a selection an undo replaced.
#[test]
fn direct_selection_follows_its_anchor() {
    let mut host = path_host();
    let doc = host.document.as_mut().unwrap();
    doc.work_path = Some(VectorPath { sub_paths: vec![corner_path(&[(4.0, 4.0), (10.0, 4.0), (16.0, 4.0), (22.0, 4.0)], false)], ..VectorPath::default() });
    doc.active_path = Some(ActivePath::Work);
    doc.commit("Path");
    let mut manager = ToolManager::new(&host);
    let anchors = |h: &TestHost| h.document.as_ref().unwrap().work_path.as_ref().unwrap().sub_paths[0].anchors.iter().map(|a| a.point.x).collect::<Vec<_>>();
    manager.select(&mut host, ToolId::DirectSelection);
    manager.pointer_down(&mut host, &screen_at(10.0, 4.0));
    manager.pointer_up(&mut host, &screen_at(10.0, 4.0));
    manager.select(&mut host, ToolId::DeleteAnchorPoint);
    manager.pointer_down(&mut host, &screen_at(4.0, 4.0));
    manager.pointer_up(&mut host, &screen_at(4.0, 4.0));
    manager.select(&mut host, ToolId::DirectSelection);
    manager.key_down(&mut host, Key::Right, Modifiers::default());
    assert_eq!(anchors(&host), vec![11.0, 16.0, 22.0], "the anchor selected before moves");
    // Another document at the same history generation: the selection isn't its.
    let mut other = PhotoDocument::with_options(32, 24, 72.0, false, None);
    other.work_path = Some(VectorPath { sub_paths: vec![corner_path(&[(11.0, 4.0), (16.0, 4.0)], false)], ..VectorPath::default() });
    other.active_path = Some(ActivePath::Work);
    let first = host.document.replace(other).unwrap();
    assert!(!manager.key_down(&mut host, Key::Right, Modifiers::default()));
    assert_eq!(anchors(&host), vec![11.0, 16.0]);
    host.document = Some(first);
    // After an undo the restored anchor isn't drawn selected.
    manager.key_down(&mut host, Key::Right, Modifiers::default());
    host.document.as_mut().unwrap().undo();
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    manager.active().draw_overlay(&host, &mut overlay);
    assert!(overlay.items.iter().all(|i| !matches!(i, OverlayItem::Handle { filled: true, .. })));
}

/// The pens draw the path Path mode picks whatever their mode, as C#'s `DrawOverlay` does, and choosing a path tool
/// makes a work path that nothing has made active the active one, as C#'s first draw does.
#[test]
fn the_pens_overlay_and_work_path_follow_csharp() {
    let mut host = path_host();
    let doc = host.document.as_mut().unwrap();
    doc.work_path = Some(VectorPath { sub_paths: vec![corner_path(&[(2.0, 2.0), (20.0, 2.0)], false)], ..VectorPath::default() });
    let mut manager = ToolManager::new(&host);
    manager.select(&mut host, ToolId::Pen);
    manager.prepare_overlay(&mut host);
    assert_eq!(host.document.as_ref().unwrap().active_path, Some(ActivePath::Work));
    // An undo that brings the work path back with nothing active: the next draw makes it active, as in C#.
    let doc = host.document.as_mut().unwrap();
    doc.commit("Work Path");
    doc.work_path = None;
    doc.active_path = None;
    doc.commit("Delete Path");
    doc.undo();
    doc.active_path = None;
    // The window draws through the manager, which prepares the overlay first.
    let items = manager.draw_overlay(&mut host);
    assert!(matches!(items.first(), Some(OverlayItem::Path { .. })));
    assert_eq!(host.document.as_ref().unwrap().active_path, Some(ActivePath::Work));
    // A shape layer active alongside the work path: Shape mode still overlays the work path.
    let shape = Layer::shape("Shape 1", sharex_photo_editor::shape::ShapeContent::new(VectorPath { sub_paths: vec![corner_path(&[(8.0, 8.0), (12.0, 12.0)], false)], ..VectorPath::default() }));
    let doc = host.document.as_mut().unwrap();
    doc.add_layer(shape, None);
    doc.active_path = Some(ActivePath::Work);
    manager.set_option(&mut host, "mode", OptionValue::Index(0));
    let view = host.view.clone().unwrap();
    let mut overlay = Overlay::new(&view);
    manager.active().draw_overlay(&host, &mut overlay);
    let Some(OverlayItem::Path { figures, .. }) = overlay.items.first() else { panic!("{:?}", overlay.items.first()) };
    assert_eq!(figures[0].start, view.doc_to_screen(Point::new(2.0, 2.0)));
}

/// Held anchors and sub-paths are found by identity, not by value: a coincident corner or an edited copy doesn't
/// take their place.
#[test]
fn path_selections_hold_their_own_items() {
    let mut host = path_host();
    let doc = host.document.as_mut().unwrap();
    // Two contours sharing a corner at (10, 4).
    doc.work_path = Some(VectorPath {
        sub_paths: vec![corner_path(&[(4.0, 4.0), (10.0, 4.0), (10.0, 10.0)], true), corner_path(&[(10.0, 4.0), (16.0, 4.0), (16.0, 10.0)], true)],
        ..VectorPath::default()
    });
    doc.active_path = Some(ActivePath::Work);
    let mut manager = ToolManager::new(&host);
    let point = |h: &TestHost, s: usize, i: usize| h.document.as_ref().unwrap().work_path.as_ref().unwrap().sub_paths[s].anchors[i].point;
    // Direct Selection takes the first contour's corner at (10, 4).
    manager.select(&mut host, ToolId::DirectSelection);
    manager.pointer_down(&mut host, &screen_at(10.0, 4.0));
    manager.pointer_up(&mut host, &screen_at(10.0, 4.0));
    // Path Selection moves that first contour away.
    manager.select(&mut host, ToolId::PathSelection);
    manager.pointer_down(&mut host, &screen_at(5.0, 5.0));
    manager.pointer_move(&mut host, &screen_at(5.0, 7.0));
    manager.pointer_up(&mut host, &screen_at(5.0, 7.0));
    assert_eq!(point(&host, 0, 1), Point::new(10.0, 6.0));
    // Back in Direct Selection, Right moves the corner it took, not the other contour's at (10, 4).
    manager.select(&mut host, ToolId::DirectSelection);
    manager.key_down(&mut host, Key::Right, Modifiers::default());
    assert_eq!(point(&host, 0, 1), Point::new(11.0, 6.0));
    assert_eq!(point(&host, 1, 0), Point::new(10.0, 4.0));
    // Path Selection Alt-copies the second contour (selecting the copy), an anchor of the copy is deleted, and
    // Delete removes the copy, not the original.
    manager.select(&mut host, ToolId::PathSelection);
    manager.pointer_down(&mut host, &screen_at(15.0, 5.0));
    let alt = ToolInput { modifiers: Modifiers { alt: true, ..Modifiers::default() }, ..screen_at(15.0, 5.0) };
    manager.pointer_down(&mut host, &alt);
    manager.pointer_up(&mut host, &alt);
    let doc = host.document.as_mut().unwrap();
    let path = doc.work_path.as_mut().unwrap();
    assert_eq!(path.sub_paths.len(), 3);
    path.sub_paths[2].anchors.remove(2);
    manager.key_down(&mut host, Key::Delete, Modifiers::default());
    let path = host.document.as_ref().unwrap().work_path.as_ref().unwrap();
    assert_eq!(path.sub_paths.len(), 2);
    assert_eq!(path.sub_paths[1].anchors.len(), 3, "the original contour stays");
}

/// A held anchor follows its path when the path moves to another place in the document: the work path saved as a
/// path, an earlier saved path deleted (C#'s tools hold the objects).
#[test]
fn a_held_anchor_follows_its_path_to_another_slot() {
    let mut host = path_host();
    let doc = host.document.as_mut().unwrap();
    doc.work_path = Some(VectorPath { sub_paths: vec![corner_path(&[(4.0, 4.0), (10.0, 4.0)], false)], ..VectorPath::default() });
    doc.active_path = Some(ActivePath::Work);
    let mut manager = ToolManager::new(&host);
    manager.select(&mut host, ToolId::DirectSelection);
    manager.pointer_down(&mut host, &screen_at(10.0, 4.0));
    manager.pointer_up(&mut host, &screen_at(10.0, 4.0));
    // Save the work path behind another saved path, as Paths > Save Path does with the same path.
    let doc = host.document.as_mut().unwrap();
    let work = doc.work_path.take().unwrap();
    doc.paths.push(NamedPath { name: "Other".into(), path: VectorPath { sub_paths: vec![corner_path(&[(20.0, 20.0), (24.0, 20.0)], false)], ..VectorPath::default() } });
    doc.paths.push(NamedPath { name: "Path 1".into(), path: work });
    doc.active_path = Some(ActivePath::Saved(1));
    assert!(manager.key_down(&mut host, Key::Right, Modifiers::default()));
    assert_eq!(host.document.as_ref().unwrap().paths[1].path.sub_paths[0].anchors[1].point, Point::new(11.0, 4.0));
    // Delete the earlier saved path: the one held moves to index 0.
    let doc = host.document.as_mut().unwrap();
    doc.paths.remove(0);
    doc.active_path = Some(ActivePath::Saved(0));
    assert!(manager.key_down(&mut host, Key::Right, Modifiers::default()));
    assert_eq!(host.document.as_ref().unwrap().paths[0].path.sub_paths[0].anchors[1].point, Point::new(12.0, 4.0));
}

/// The Type tools' overlay: the drag's rectangle once it is longer than 4 pixels, and the paragraph box in the accent
/// colour while its text is edited.
#[test]
fn type_tool_overlay() {
    let mut host = path_host();
    let mut manager = ToolManager::new(&host);
    manager.select(&mut host, ToolId::HorizontalType);
    let lines = |manager: &mut ToolManager, host: &mut TestHost| -> Vec<OverlayPen> {
        manager.draw_overlay(host).into_iter().map(|i| match i {
            OverlayItem::Line { pen, .. } => pen,
            other => panic!("{other:?}"),
        }).collect()
    };
    manager.pointer_down(&mut host, &screen_at(2.0, 2.0));
    manager.pointer_move(&mut host, &screen_at(4.0, 4.0));
    assert!(lines(&mut manager, &mut host).is_empty(), "under 4 pixels");
    manager.pointer_move(&mut host, &screen_at(20.0, 14.0));
    assert_eq!(lines(&mut manager, &mut host), vec![OverlayPen::Light; 4]);
    manager.pointer_up(&mut host, &screen_at(20.0, 14.0));
    assert!(host.is_text_editing());
    assert_eq!(lines(&mut manager, &mut host), vec![OverlayPen::Accent; 4]);
    // Committing through the manager (another tool, or Enter) ends the editing; the empty layer goes.
    manager.commit(&mut host);
    assert!(!host.is_text_editing());
    assert!(lines(&mut manager, &mut host).is_empty());
    assert_eq!(host.document.as_ref().unwrap().root().children().len(), 1);
}

/// `finish_mask_editing` on its own, as the window calls it: a committed text becomes the selection and its layer
/// goes; a blank one only goes.
#[test]
fn type_mask_finishes_into_the_selection() {
    let mut host = one_layer_host();
    let text = TextContent { text: "W".into(), font_size: 20.0, position: Point::new(2.0, 2.0), box_size: sharex_photo_editor::Size::new(28.0, 20.0), ..TextContent::default() };
    let add = |host: &mut TestHost, text: TextContent| {
        let layer = Layer::text("Mask", text);
        let id = layer.id();
        host.document.as_mut().unwrap().add_layer(layer, None);
        id
    };
    assert!(!finish_mask_editing(&mut TestHost::new(), 1, true), "no document");
    let base = host.document.as_ref().unwrap().active_layer.unwrap();
    assert!(!finish_mask_editing(&mut host, base, true), "not a text layer");
    assert!(host.document.as_ref().unwrap().find_layer(base).is_some());
    let id = add(&mut host, TextContent { text: "  \n ".into(), ..text.clone() });
    assert!(finish_mask_editing(&mut host, id, true));
    let doc = host.document.as_ref().unwrap();
    assert!(doc.find_layer(id).is_none() && doc.selection().is_none());
    assert_eq!(doc.history().entries().len(), 1);

    if sharex_photo_editor::font::families().is_empty() {
        println!("no font is installed: skipping the type mask's selection");
        return;
    }
    let id = add(&mut host, text);
    assert!(finish_mask_editing(&mut host, id, true));
    let doc = host.document.as_ref().unwrap();
    assert!(doc.find_layer(id).is_none());
    let selection = doc.selection().expect("a selection");
    assert!(selection.data().contains(&255));
    assert_eq!(doc.history().current().unwrap().name, sharex_l10n::tr(sharex_l10n::photo_editor::TypeTools_TypeMask));
}

/// Editing only text layers; after an undo the edited layer is no longer the document's, and the editing keeps the
/// box's text to itself (C#'s detached layer object) instead of writing into the layer the undo brought back.
#[test]
fn text_editing_lets_go_of_a_replaced_layer() {
    let mut host = one_layer_host();
    let base = host.document.as_ref().unwrap().active_layer.unwrap();
    assert!(TextEditing::begin(&mut host, base, false).is_none(), "not a text layer");

    let layer = Layer::text("Note", TextContent { text: "Old".into(), ..TextContent::default() });
    let id = layer.id();
    let doc = host.document.as_mut().unwrap();
    doc.add_layer(layer, None);
    doc.commit("Add");
    let mut editing = TextEditing::begin(&mut host, id, false).unwrap();
    assert!(!host.document.as_ref().unwrap().find_layer(id).unwrap().visible, "inline editing hides the layer");
    editing.set_text(&mut host, "New");
    host.document.as_mut().unwrap().undo();
    host.document.as_mut().unwrap().redo();
    editing.set_text(&mut host, "Newer");
    editing.end(&mut host, ToolId::HorizontalType, true);
    let doc = host.document.as_ref().unwrap();
    let layer = doc.find_layer(id).unwrap();
    // The layer the redo brought back is as it was when its state was captured.
    let LayerContent::Text(t) = &layer.content else { panic!() };
    assert_eq!((t.text.as_str(), layer.visible), ("Old", true));
    assert_eq!(doc.history().current().unwrap().name, sharex_l10n::tr(sharex_l10n::photo_editor::PropertiesPanel_EditTypeLayer));
}

/// How the edited layer left the document decides what a cancel does, as C#'s `RemoveLayer` on its old object: a
/// layer deleted on its own has no parent, so nothing happens; one deleted with its group is still in that group, so
/// its id leaves the selected layers.
#[test]
fn text_editing_ends_by_how_the_layer_left() {
    for with_group in [false, true] {
        let mut host = one_layer_host();
        let doc = host.document.as_mut().unwrap();
        let root = doc.root().id();
        let group = Layer::group("Group");
        let group_id = group.id();
        doc.add_to_group(root, group, None);
        let layer = Layer::text("Note", TextContent { text: "Abc".into(), ..TextContent::default() });
        let id = layer.id();
        doc.add_to_group(group_id, layer, None);
        doc.active_layer = Some(id);
        let mut editing = TextEditing::begin(&mut host, id, true).unwrap();
        let doc = host.document.as_mut().unwrap();
        doc.remove_layer(if with_group { group_id } else { id });
        doc.selected_layer_ids.insert(id);
        // The window's invalidation after the command.
        editing.sync(&mut host);
        editing.end(&mut host, ToolId::HorizontalType, false);
        let doc = host.document.as_ref().unwrap();
        assert_eq!(doc.selected_layer_ids.contains(&id), !with_group, "with_group={with_group}");
        assert_eq!(doc.root().children().len(), if with_group { 1 } else { 2 });
    }
}

/// With tracking C# draws each character with its own `DrawText`, so characters the tracking makes overlap build up:
/// two coinciding letters at half alpha reach three quarters, where one fill of their outline stays at half.
#[test]
fn tracked_characters_blend_one_by_one() {
    if sharex_photo_editor::font::families().is_empty() {
        println!("no font is installed: skipping the tracked text");
        return;
    }
    let base = TextContent { text: "H".into(), font_size: 40.0, color: Color::rgba(0, 0, 0, 128), position: Point::new(4.0, 4.0), ..TextContent::default() };
    let advance = base.font().measure_text("H");
    let max_alpha = |t: &TextContent| {
        let mut target = Pixmap::new(80, 80).unwrap();
        t.render(&mut target, 0, 0);
        target.data().chunks_exact(4).map(|p| p[3]).max().unwrap()
    };
    let single = max_alpha(&base);
    // The second H lands on the first: the tracking takes back its whole advance.
    let doubled = max_alpha(&TextContent { text: "HH".into(), tracking: -advance * 1000.0 / 40.0, ..base.clone() });
    assert!((127..=129).contains(&single), "{single}");
    assert!((190..=193).contains(&doubled), "{doubled}");
    // Faux bold grows each glyph, filled once: still two blends where they overlap, as in Skia.
    let bold = TextContent { faux_bold: true, ..base };
    let bold_doubled = max_alpha(&TextContent { text: "HH".into(), tracking: -bold.font().measure_text("H") * 1000.0 / 40.0, ..bold.clone() });
    assert!((127..=129).contains(&max_alpha(&bold)), "{}", max_alpha(&bold));
    assert!((190..=193).contains(&bold_doubled), "{bold_doubled}");
}

/// Faux bold on a CFF font, whose outlines wind counter-clockwise: the outline is reversed before it joins its stroke,
/// as Skia's stroke-and-fill does, so the grown stem is solid; unreversed, the two cancel along the stroke's inside.
#[test]
fn faux_bold_cff_stems_are_solid() {
    if !sharex_photo_editor::font::Font::family_exists("Source Han Sans JP") {
        println!("Source Han Sans JP is not installed: skipping the CFF faux bold stem");
        return;
    }
    let text = TextContent {
        text: "I".into(),
        font_family: "Source Han Sans JP".into(),
        font_size: 96.0,
        faux_bold: true,
        anti_alias: sharex_photo_editor::text::TextAntiAlias::None,
        position: Point::new(8.0, 8.0),
        ..TextContent::default()
    };
    let mut target = Pixmap::new(140, 160).unwrap();
    text.render(&mut target, 0, 0);
    let w = target.width() as usize;
    let alpha: Vec<u8> = target.data().chunks_exact(4).map(|p| p[3]).collect();
    let rows: Vec<usize> = (0..target.height() as usize).filter(|&y| alpha[y * w..(y + 1) * w].iter().any(|&a| a > 0)).collect();
    assert!(!rows.is_empty(), "no ink");
    let y = rows[rows.len() / 2];
    let row = &alpha[y * w..(y + 1) * w];
    let runs = row.windows(2).filter(|p| p[0] == 0 && p[1] > 0).count() + (row[0] > 0) as usize;
    assert_eq!(runs, 1, "row {y}: {:?}", row.iter().map(|&a| (a > 0) as u8).collect::<Vec<_>>());
}

/// Faux bold grows each glyph on its own, as Skia does: a glyph that winds the other way (Cyrillic Э in Arial) does not
/// turn the next one's outline round, so the I's stem is as solid beside it as alone.
#[test]
fn faux_bold_grows_each_glyph_on_its_own() {
    if !sharex_photo_editor::font::Font::family_exists("Arial") {
        println!("Arial is not installed: skipping the faux bold glyphs");
        return;
    }
    let first_run = |text: &str| {
        let t = TextContent {
            text: text.into(),
            font_family: "Arial".into(),
            font_size: 140.0,
            faux_bold: true,
            anti_alias: sharex_photo_editor::text::TextAntiAlias::None,
            position: Point::new(8.0, 8.0),
            ..TextContent::default()
        };
        let mut target = Pixmap::new(260, 200).unwrap();
        t.render(&mut target, 0, 0);
        let w = target.width() as usize;
        let alpha: Vec<u8> = target.data().chunks_exact(4).map(|p| p[3]).collect();
        // The middle of the I's stem.
        let rows: Vec<usize> = (0..target.height() as usize).filter(|&y| alpha[y * w..y * w + 40].iter().any(|&a| a > 0)).collect();
        let y = rows[rows.len() / 2];
        let row: Vec<bool> = alpha[y * w..(y + 1) * w].iter().map(|&a| a > 0).collect();
        let start = row.iter().position(|&a| a).unwrap();
        let end = start + row[start..].iter().position(|&a| !a).unwrap();
        (y, start, end)
    };
    assert_eq!(first_run("I\u{42D}"), first_run("I"));
}
