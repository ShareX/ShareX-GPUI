//! Image effects in the editor: the effect browser (`EffectBrowserPanel`), a floating panel with a search box,
//! Recent, Favorites and one group per effect category, and the effect panel on the right
//! (`SchemaDrivenEffectDialog`), whose controls come from the effect's parameters and which previews the effect
//! live on the canvas until Apply or Cancel.
//!
//! The preview runs on a background thread, so dragging a slider over a big image does not stall the window; a
//! newer value starts a new run when the last one ends, and only the newest result is shown. The document shows
//! the preview without an undo step; Apply puts the original back and applies the effect as one undo step, moving
//! the annotations with the image for rotations, flips, resizes and crops.

use crate::view::EditorView;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use image::RgbaImage;
use sharex_annotate::{Changes, ImageTransform, Rgba8};
use sharex_imaging::effects::{self, EffectCategory, EffectDefinition, EffectKind, Operation, ParamKind, Value, Values};
use sharex_l10n::{image_editor as s, tr};
use sharex_theme::Palette;
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

/// The effect panel's width: 250 plus a 16px margin on both sides (`editor-sidebar.open`).
pub(crate) const SIDEBAR_WIDTH: f32 = 282.0;
/// A parameter label's line box above its list, color, number or text box: the panel's 13px TextBlock is 18px tall on
/// ShareX (measured), a pixel more than GPUI's line.
const LABEL_HEIGHT: f32 = 18.0;
/// Entries kept in Recent (`MaxRecentEffects`).
const MAX_RECENT: usize = 10;

#[derive(Default)]
pub(crate) struct EffectsState {
    /// The effect browser is open (`IsEffectBrowserVisible`).
    pub(crate) browser_open: bool,
    search: Option<(Entity<InputState>, Subscription)>,
    /// The effect panel, while an effect is being previewed.
    pub(crate) session: Option<EffectSession>,
}

/// An effect open in the effect panel.
pub(crate) struct EffectSession {
    def: &'static EffectDefinition,
    values: Values,
    /// The image before the effect.
    original: Arc<RgbaImage>,
    /// The image the document shows: the original, or the newest preview.
    shown: Arc<RgbaImage>,
    /// Bumped on every value change; `shown_version` is the version `shown` was made from (0: the original).
    version: u64,
    shown_version: u64,
    running: bool,
    /// Tells this session's background previews from those of an earlier one.
    id: u64,
    /// Text boxes of number, text and file path parameters, by parameter index.
    inputs: Vec<Option<(Entity<InputState>, Subscription)>>,
    /// The parameter whose list is open.
    choice_open: Option<usize>,
    picker: Option<(usize, Entity<ColorPicker>, Subscription)>,
}

/// The localized name of an effect (`EffectBrowserLocalization.GetEffectName`).
fn effect_name(def: &EffectDefinition) -> &'static str {
    sharex_l10n::tr_name(s::CATALOG, &format!("EffectBrowserPanel_Effect_{}", def.id)).unwrap_or(def.name)
}

/// The favorite effects menu: the favorites by browser label, ignoring case, each with its icon; choosing one runs
/// it as choosing it in the browser does.
pub(crate) fn favorite_effects_menu(view: &Entity<EditorView>, favorites: &[String]) -> Vec<sharex_ui::menu::MenuEntry> {
    let mut defs: Vec<&'static EffectDefinition> = favorites.iter().filter_map(|id| sharex_imaging::effects::find(id)).collect();
    defs.sort_by_key(|d| browser_label(d).to_lowercase());
    defs.dedup_by_key(|d| d.id);
    defs.into_iter()
        .map(|def| {
            let view = view.clone();
            sharex_ui::menu::MenuEntry::item(Some(def.icon), browser_label(def), None, move |window, cx| {
                view.update(cx, |v, cx| {
                    v.popup = None;
                    v.choose_effect(def, window, cx);
                })
            })
        })
        .collect()
}

/// The browser label: the name, with "..." when it opens the effect panel.
pub(crate) fn browser_label(def: &EffectDefinition) -> String {
    let name = effect_name(def);
    if def.opens_panel() { format!("{name}...") } else { name.to_string() }
}

fn category_name(c: EffectCategory) -> &'static str {
    sharex_l10n::tr_name(s::CATALOG, &format!("EffectBrowserPanel_Category_{}", c.name())).unwrap_or(c.name())
}

/// `0.##`: up to two decimals, no trailing zeros.
fn format_value(v: f64) -> String {
    let s = format!("{:.2}", (v * 100.0).round() / 100.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_string() } else { s.to_string() }
}

/// A group of the browser: its title, its hint, the effects and whether it is Recent or Favorites.
struct Group {
    title: String,
    hint: Option<&'static str>,
    pinned: bool,
    is_recent: bool,
    effects: Vec<&'static EffectDefinition>,
    best: u32,
}

/// The browser's groups for `query`: Recent and Favorites first, then the categories; while searching each group
/// shows its matches, best first, and the categories are ordered by their best match (`ApplyCurrentFilter`).
fn groups(query: &str, recent: &[String], favorites: &[String]) -> Vec<Group> {
    let resolve = |ids: &[String]| -> Vec<&'static EffectDefinition> {
        let mut out: Vec<&'static EffectDefinition> = Vec::new();
        for id in ids {
            if let Some(d) = effects::find(id)
                && !out.iter().any(|o| o.id == d.id)
            {
                out.push(d);
            }
        }
        out
    };
    let mut recent_effects = resolve(recent);
    recent_effects.truncate(MAX_RECENT);
    let mut all = vec![
        Group { title: tr(s::EffectBrowserPanel_Recent).into(), hint: Some(tr(s::EffectBrowserPanel_RecentHint)), pinned: true, is_recent: true, effects: recent_effects, best: 0 },
        Group { title: tr(s::EffectBrowserPanel_Favorites).into(), hint: Some(tr(s::EffectBrowserPanel_FavoritesHint)), pinned: true, is_recent: false, effects: resolve(favorites), best: 0 },
    ];
    for c in EffectCategory::ALL {
        let mut list: Vec<&'static EffectDefinition> = effects::catalog().iter().filter(|d| d.category == c).collect();
        list.sort_by_key(|d| browser_label(d).to_uppercase());
        all.push(Group { title: category_name(c).into(), hint: None, pinned: false, is_recent: false, effects: list, best: 0 });
    }
    for g in &mut all {
        g.title = format!("{} ({})", g.title, g.effects.len());
        if query.trim().is_empty() {
            continue;
        }
        let mut scored: Vec<(u32, &'static EffectDefinition)> = g
            .effects
            .iter()
            .map(|d| (crate::effect_search::score(query, &browser_label(d), d.description, d.id), *d))
            .filter(|(score, _)| *score > 0)
            .collect();
        scored.sort_by(|a, b| {
            let (la, lb) = (browser_label(a.1), browser_label(b.1));
            b.0.cmp(&a.0).then(la.chars().count().cmp(&lb.chars().count())).then(la.to_uppercase().cmp(&lb.to_uppercase()))
        });
        g.best = scored.first().map_or(0, |s| s.0);
        g.effects = scored.into_iter().map(|(_, d)| d).collect();
    }
    if !query.trim().is_empty() {
        // A stable sort keeps the default order of categories with the same best match.
        let (pinned, mut rest): (Vec<Group>, Vec<Group>) = all.into_iter().partition(|g| g.pinned);
        rest.sort_by_key(|g| std::cmp::Reverse(g.best));
        all = pinned.into_iter().chain(rest).collect();
    }
    all.retain(|g| !g.effects.is_empty());
    all
}

/// Adds `id` to the top of Recent (`RegisterRecentEffect`).
fn push_recent(recent: &mut Vec<String>, id: &str) {
    recent.retain(|r| effects::normalize_id(r) != id);
    recent.insert(0, id.to_string());
    recent.truncate(MAX_RECENT);
}

/// Adds or removes `id` in Favorites (`TryToggleFavorite`).
fn toggle_favorite(favorites: &mut Vec<String>, id: &str) {
    let before = favorites.len();
    favorites.retain(|f| effects::find(f).is_none_or(|d| d.id != id));
    if favorites.len() == before {
        favorites.push(id.to_string());
    }
}

impl EffectSession {
    /// Whether the document shows this session's image (the original or its preview).
    pub(crate) fn shows(&self, image: &Arc<RgbaImage>) -> bool {
        Arc::ptr_eq(image, &self.shown)
    }
}

impl EditorView {
    /// Whether a text box of the browser or the effect panel has the keyboard focus.
    pub(crate) fn effects_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        if self.effects.browser_open {
            return true;
        }
        self.effects.session.as_ref().is_some_and(|s| {
            s.inputs.iter().flatten().any(|(state, _)| state.focus_handle(cx).is_focused(window))
                || s.picker.is_some()
        })
    }

    pub(crate) fn effect_panel_open(&self) -> bool {
        self.effects.session.is_some()
    }

    /// The Image effects item (`ToggleEffectsPanelCommand`): opens the browser, closes it, or goes back to it from
    /// the effect panel, cancelling the preview.
    pub(crate) fn toggle_effects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.effects.browser_open {
            self.effects.browser_open = false;
        } else {
            self.cancel_effect(window, cx);
            self.open_effect_browser(window, cx);
        }
        cx.notify();
    }

    fn open_effect_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.effects.browser_open = true;
        // The search box starts empty and focused (`FocusSearchBox`).
        let state = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&state, window, |_: &mut EditorView, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        let focus = state.focus_handle(cx);
        window.focus(&focus, cx);
        self.effects.search = Some((state, sub));
        cx.notify();
    }

    pub(crate) fn close_effect_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.effects.browser_open {
            // The search box stays until the next opening, so the closing browser keeps its list.
            self.effects.browser_open = false;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// An effect was chosen in the browser: applied at once, or opened in the effect panel.
    pub(crate) fn choose_effect(&mut self, def: &'static EffectDefinition, window: &mut Window, cx: &mut Context<Self>) {
        push_recent(&mut self.editor.options.recent_effects, def.id);
        self.close_effect_browser(window, cx);
        if def.immediate {
            self.run_effect(def, &def.defaults(), None, window, cx);
            return;
        }
        let mut values = def.defaults();
        // Crop and Resize image start at the image size (`ShowEditorOperationDialog`).
        if matches!(def.kind, EffectKind::Operation(Operation::Crop | Operation::ResizeImage)) {
            values.set_key("width", Value::Number(self.editor.document.width() as f64));
            values.set_key("height", Value::Number(self.editor.document.height() as f64));
        }
        let mut inputs = Vec::with_capacity(def.params.len());
        for (i, p) in def.params.iter().enumerate() {
            let text = match (&p.kind, values.get(i)) {
                (ParamKind::Number { .. }, Value::Number(v)) => Some(p.display(*v)),
                (ParamKind::Text { .. } | ParamKind::FilePath { .. }, Value::Text(t)) => Some(t.clone()),
                _ => None,
            };
            // A number is a `NumericUpDown` in C#, text and a file path are `TextBox`es.
            inputs.push(text.map(|t| {
                let input = self.effect_input(i, t, window, cx);
                if matches!(p.kind, ParamKind::Number { .. }) {
                    sharex_ui::text_undo::number_box(&input.0, cx);
                }
                input
            }));
        }
        let original = self.editor.document.image.clone();
        static SESSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        self.effects.session = Some(EffectSession {
            id: SESSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            def,
            values,
            shown: original.clone(),
            original,
            version: 1,
            shown_version: 0,
            running: false,
            inputs,
            choice_open: None,
            picker: None,
        });
        self.popup = None;
        self.preview_effect(window, cx);
        cx.notify();
    }

    fn effect_input(&mut self, index: usize, text: String, window: &mut Window, cx: &mut Context<Self>) -> (Entity<InputState>, Subscription) {
        let state = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let sub = cx.subscribe_in(&state, window, move |this: &mut EditorView, state, e: &InputEvent, window, cx| {
            if !matches!(e, InputEvent::Change) {
                return;
            }
            let text = state.read(cx).value().to_string();
            let Some(session) = this.effects.session.as_ref() else { return };
            let value = match session.def.params[index].kind {
                ParamKind::Number { .. } => match text.trim().parse::<f64>() {
                    Ok(v) if v.is_finite() => Value::Number(v),
                    _ => return,
                },
                _ => Value::Text(text),
            };
            this.set_effect_value(index, value, false, window, cx);
        });
        (state, sub)
    }

    /// Sets parameter `index` and previews the effect again. `sync_input` writes the value back into its text box
    /// (spin buttons).
    fn set_effect_value(&mut self, index: usize, value: Value, sync_input: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.as_mut() else { return };
        if !session.values.set(index, value) {
            return;
        }
        session.version += 1;
        if sync_input
            && let (Some(Some((state, _))), Value::Number(v)) = (session.inputs.get(index), session.values.get(index))
        {
            let text = session.def.params[index].display(*v);
            state.set_text(text, window, cx);
        }
        self.preview_effect(window, cx);
        cx.notify();
    }

    /// Runs the effect on the original in the background and shows the result, unless something newer is running
    /// or the image changed in the meantime.
    fn preview_effect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.as_mut() else { return };
        if session.running || session.shown_version == session.version {
            return;
        }
        session.running = true;
        let (def, values, original, version, id) = (session.def, session.values.clone(), session.original.clone(), session.version, session.id);
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn("editor-effect-preview", move || def.apply(&original, &values)).await;
            let _ = this.update_in(cx, |v, window, cx| {
                // A preview of a closed session is dropped.
                let Some(session) = v.effects.session.as_mut().filter(|s| s.id == id) else { return };
                session.running = false;
                let Ok(result) = result else { return };
                // Something else replaced the image (undo, a new file): this preview is stale.
                if !Arc::ptr_eq(&v.editor.document.image, &session.shown) {
                    return;
                }
                let shown = Arc::new(result);
                session.shown = shown.clone();
                session.shown_version = version;
                let original = session.original.clone();
                v.show_effect_image(shown, original, window, cx);
                v.preview_effect(window, cx);
            });
        })
        .detach();
    }

    /// Shows `image`, a preview of an effect on `original` or `original` itself, without an undo step.
    fn show_effect_image(&mut self, image: Arc<RgbaImage>, original: Arc<RgbaImage>, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.show_preview(image, original);
        self.apply_changes(Changes::ALL, window, cx);
    }

    /// Cancel (Escape, the Image effects item, another image): the original comes back (`CancelEffectPreview`).
    pub(crate) fn cancel_effect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.take() else { return };
        if Arc::ptr_eq(&self.editor.document.image, &session.shown) && !Arc::ptr_eq(&session.shown, &session.original) {
            self.show_effect_image(session.original.clone(), session.original, window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Apply: the original comes back and the effect is applied to it as one undo step.
    fn apply_effect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.take() else { return };
        window.focus(&self.focus, cx);
        if !Arc::ptr_eq(&self.editor.document.image, &session.shown) {
            cx.notify();
            return;
        }
        let EffectSession { def, values, original, shown, version, shown_version, .. } = session;
        let preview = (shown_version == version && !Arc::ptr_eq(&shown, &original)).then_some(shown);
        // The original is shown again first, so an effect that ends up changing nothing leaves no preview behind. The
        // preview is then the image's only owner, and is taken without a copy.
        self.show_effect_image(original.clone(), original, window, cx);
        let preview = preview.map(Arc::unwrap_or_clone);
        self.run_effect(def, &values, preview, window, cx);
    }

    /// Applies `def` to the image as one undo step and shows its notification. `preview` is the effect's result
    /// on the current image when it is already known.
    fn run_effect(&mut self, def: &'static EffectDefinition, values: &Values, preview: Option<RgbaImage>, window: &mut Window, cx: &mut Context<Self>) {
        use sharex_icons::{app, image_editor};
        let src = self.editor.document.image.clone();
        let size = src.dimensions();
        let mut preview = preview;
        let mut result = || preview.take().unwrap_or_else(|| def.apply(&src, values));
        let (changes, note): (Changes, Option<(&'static str, String)>) = match def.kind {
            EffectKind::Image => {
                let changes = self.editor.apply_image_operation(result(), ImageTransform::None);
                // `ShowEffectAppliedNotification("Applied {Name}")`.
                (changes, Some((app::SPARKLES, tr(s::EffectBrowserPanel_EffectApplied).replace("{0}", effect_name(def)))))
            }
            EffectKind::Operation(op) => match op {
                Operation::AutoCrop => {
                    let (image, (x, y)) = effects::auto_crop(&src, values.int("tolerance").clamp(0, 255) as u8);
                    let changes = self.editor.apply_image_operation(image, ImageTransform::Translate { dx: -(x as f32), dy: -(y as f32) });
                    (changes, Some((image_editor::CROP, tr(s::MainViewModel_ImageAutoCropped).to_string())))
                }
                Operation::Crop => {
                    let (w, h) = (values.int("width"), values.int("height"));
                    if w <= 0 || h <= 0 {
                        (Changes::NONE, None)
                    } else {
                        let rect = sharex_annotate::Rect::from_xywh(values.int("x") as f32, values.int("y") as f32, w as f32, h as f32);
                        let changes = self.editor.crop(rect);
                        if changes.any() {
                            self.apply_changes(changes, window, cx);
                            self.notify_size(image_editor::CROP, tr(s::MainViewModel_ImageCropped), cx);
                        }
                        (Changes::NONE, None)
                    }
                }
                Operation::ResizeImage => {
                    let image = result();
                    let (sx, sy) = (image.width() as f32 / size.0 as f32, image.height() as f32 / size.1 as f32);
                    let changes = self.editor.apply_image_operation(image, ImageTransform::Scale { sx, sy });
                    (changes, Some((image_editor::IMAGE, tr(s::MainViewModel_ImageResized).to_string())))
                }
                Operation::ResizeCanvas if size.0 as i64 + values.int("left") as i64 + values.int("right") as i64 <= 0
                    || size.1 as i64 + values.int("top") as i64 + values.int("bottom") as i64 <= 0 =>
                {
                    // Nothing would be left: the C# effect keeps the image, so nothing moves either.
                    (Changes::NONE, None)
                }
                Operation::ResizeCanvas => {
                    let (left, top) = (values.int("left") as f32, values.int("top") as f32);
                    let changes = self.editor.apply_image_operation(result(), ImageTransform::Translate { dx: left, dy: top });
                    (changes, Some((app::WALLPAPER, tr(s::MainViewModel_CanvasResized).to_string())))
                }
                Operation::RotateCustomAngle => {
                    let angle = values.f32("angle");
                    let image = result();
                    let t = ImageTransform::turn(angle, size, image.dimensions());
                    let changes = self.editor.apply_image_operation(image, t);
                    let degrees = format_value(angle as f64);
                    (changes, Some((app::ROTATE_RIGHT, tr(s::MainViewModel_ImageRotatedByDegrees).replace("{0}", &degrees))))
                }
                Operation::Rotate90Clockwise | Operation::Rotate90CounterClockwise | Operation::Rotate180 => {
                    let (angle, icon, text) = match op {
                        Operation::Rotate90Clockwise => (90.0, app::ROTATE_RIGHT, s::MainViewModel_ImageRotated90Clockwise),
                        Operation::Rotate90CounterClockwise => (-90.0, app::ROTATE_LEFT, s::MainViewModel_ImageRotated90CounterClockwise),
                        _ => (180.0, app::ROTATE_RIGHT, s::MainViewModel_ImageRotated180),
                    };
                    let image = result();
                    let t = ImageTransform::turn(angle, size, image.dimensions());
                    (self.editor.apply_image_operation(image, t), Some((icon, tr(text).to_string())))
                }
                Operation::FlipHorizontal | Operation::FlipVertical => {
                    let horizontal = op == Operation::FlipHorizontal;
                    let t = ImageTransform::Flip { horizontal, vertical: !horizontal, width: size.0 as f32, height: size.1 as f32 };
                    let text = if horizontal { s::MainViewModel_ImageFlippedHorizontally } else { s::MainViewModel_ImageFlippedVertically };
                    (self.editor.apply_image_operation(result(), t), Some((app::SPARKLES, tr(text).to_string())))
                }
            },
        };
        self.apply_changes(changes, window, cx);
        if let (true, Some((icon, text))) = (changes.any(), note) {
            self.notify(Some(icon), &text, cx);
        }
        cx.notify();
    }

    fn effect_picker(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.as_mut() else { return };
        if session.picker.as_ref().is_some_and(|(i, ..)| *i == index) {
            self.close_effect_picker(cx);
            return;
        }
        let Value::Color([r, g, b, a]) = *session.values.get(index) else { return };
        let picker = cx.new(|cx| ColorPicker::new(Rgba8 { r, g, b, a }, window, cx));
        let sub = cx.subscribe_in(&picker, window, move |this: &mut EditorView, _, e: &ColorPickerEvent, window, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                this.set_effect_value(index, Value::Color(c.to_array()), false, window, cx);
            }
        });
        session.picker = Some((index, picker, sub));
        cx.notify();
    }

    fn close_effect_picker(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.as_mut() else { return };
        if let Some((_, picker, _)) = session.picker.take() {
            let (c, original) = {
                let p = picker.read(cx);
                (p.color(), p.original())
            };
            if c != original {
                sharex_ui::color_picker::add_recent_color(c, cx);
            }
        }
        cx.notify();
    }

    fn browse_effect_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.effects.session.as_ref() else { return };
        let (label, id) = (session.def.params[index].label, session.id);
        let title = tr(sharex_l10n::image_effects::ImageEffectOptionsPanel_Select_property).replace("{0}", label);
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().title(title), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |v, window, cx| {
                // The effect it was picked for: another may be open by now, with another box at `index`.
                let Some(session) = v.effects.session.as_ref().filter(|s| s.id == id) else { return };
                let text = path.to_string_lossy().into_owned();
                if let Some(Some((state, _))) = session.inputs.get(index) {
                    let state = state.clone();
                    state.set_text(text.clone(), window, cx);
                }
                v.set_effect_value(index, Value::Text(text), false, window, cx);
            });
        })
        .detach();
    }

    /// Keys while the effect panel or browser is open: Escape cancels or closes. Returns whether it took the key.
    pub(crate) fn effects_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if key != "escape" {
            return false;
        }
        if self.effects.browser_open {
            self.close_effect_browser(window, cx);
            return true;
        }
        if self.effects.session.as_ref().is_some_and(|s| s.choice_open.is_some() || s.picker.is_some()) {
            if let Some(s) = self.effects.session.as_mut() {
                s.choice_open = None;
            }
            self.close_effect_picker(cx);
            return true;
        }
        if self.effects.session.is_some() {
            self.cancel_effect(window, cx);
            return true;
        }
        false
    }

    /// The effect browser over the editor, with a scrim that closes it when clicked.
    pub(crate) fn effect_browser(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shadow_scale = window.scale_factor();
        let open = self.effects.browser_open;
        if !open && !self.anim.browser.visible() {
            return None;
        }
        let shown = self.anim.browser.value(crate::transition::FLOATING_PANEL);
        let scrim = self.anim.browser.value(crate::transition::SIDEBAR_FADE);
        let (search, query) = match &self.effects.search {
            Some((state, _)) => (Some(state.clone()), state.read(cx).value().to_string()),
            None => (None, String::new()),
        };
        let o = &self.editor.options;
        let groups = groups(&query, &o.recent_effects, &o.favorite_effects);
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 32.0).clamp(0.0, 800.0);
        let max_height = (f32::from(viewport.height) - 250.0).max(120.0);

        let hover = hsla(p.control_background_hover);
        // The browser's `ScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
        let list_scroll = sharex_ui::focus::keyed_scroll("effect-list", window, cx);
        let mut list = div().id("effect-list").flex_1().overflow_y_scroll().track_scroll(&list_scroll).child(div().h(px(8.0)));
        for (gi, g) in groups.into_iter().enumerate() {
            let mut header = div().flex().items_center().gap(px(6.0)).mt(px(8.0)).mb(px(8.0)).ml(px(8.0)).child(
                // `category-header`: 18px in the secondary text color, semibold as every TextBlock of the app.
                div().text_size(px(18.0)).text_color(hsla(p.text_secondary)).font_weight(gpui::FontWeight::SEMIBOLD).child(g.title.clone()),
            );
            if let Some(hint) = g.hint {
                let hint: SharedString = hint.into();
                header = header.child(
                    div()
                        .id(("effect-group-tip", gi))
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .bg(hsla(p.background_panel))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(sharex_ui::icon(sharex_icons::app::LIGHTBULB, 18.0, p.text_secondary))
                        .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(hint.clone(), w, cx)),
                );
            }
            let mut items = div().flex().flex_wrap();
            for (ei, def) in g.effects.into_iter().enumerate() {
                let description: SharedString = def.description.into();
                let is_recent = g.is_recent;
                items = items.child(
                    div()
                        .id(SharedString::from(format!("effect-{gi}-{ei}")))
                        .m(px(4.0))
                        // `effect-item`: 10,8 padding around a 24px row (the icon presenter's height): 40px tall.
                        .h(px(40.0))
                        .px(px(10.0))
                        .rounded(px(4.0))
                        .bg(hsla(p.control_background))
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(20.0)).flex().justify_center().child(sharex_ui::icon(def.icon, 16.0, p.text)))
                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::NORMAL).text_color(hsla(p.text)).child(browser_label(def)))
                        .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(description.clone(), w, cx))
                        .on_click(cx.listener(move |this, _, window, cx| this.choose_effect(def, window, cx)))
                        // A right click removes a Recent entry, elsewhere it adds or removes a favorite.
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                let o = &mut this.editor.options;
                                if is_recent {
                                    o.recent_effects.retain(|r| effects::find(r).is_none_or(|d| d.id != def.id));
                                } else {
                                    toggle_favorite(&mut o.favorite_effects, def.id);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                );
            }
            // 8px more than the category's own margin between groups, as measured on ShareX (52px from a group's last row to
            // the next header's text).
            list = list.child(div().mx(px(16.0)).mb(px(16.0)).child(header).child(items));
        }
        let list = list.child(div().h(px(8.0))).vertical_scroll_bar(&list_scroll, cx);

        let search_box = search.map(|state| {
            // Its placeholder is the box's watermark (`PlaceholderText`, set to the effect count when the panel fills).
            let placeholder = tr(s::EffectBrowserPanel_SearchCount).replace("{0}", &effects::catalog().len().to_string());
            sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(&state, cx), true, p)
                .relative()
                .h(px(40.0))
                .flex_none()
                .mx(px(16.0))
                .mt(px(16.0))
                .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0(), placeholder.clone()), &state))
                .children(sharex_ui::fields::watermark(&state, placeholder, 8.0, cx))
        });

        let panel = div()
            .id("effect-browser")
            .occlude()
            .w(px(width))
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(8.0))
            // `floating-panel`: the shadow (`0 22 40 -22 #66000000` when open), the fade and the 24px rise follow the
            // transition, which moves the shadow's numbers, blur included, from 0.
            .shadow(vec![{
                let open = sharex_ui::shadow::from_avalonia(shadow_scale, 0.0, 22.0 * shown, 40.0 * shown, -22.0 * shown, Rgba8::argb(0x66000000));
                gpui::BoxShadow { color: open.color.opacity(shown), ..open }
            }])
            .opacity(shown)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .children(search_box)
            .child(list);

        // Closing, it no longer takes the pointer (`IsHitTestVisible`). A press of any button outside the panel closes it
        // (`OnEffectBrowserOverlayPointerPressed`), a right press on the toolbar's Image effects button too.
        let overlay = div().id("effect-browser-overlay").absolute().inset_0().flex().justify_center();
        let overlay = if open {
            let close = || cx.listener(|this: &mut Self, _: &gpui::MouseDownEvent, window, cx| this.close_effect_browser(window, cx));
            overlay
                .occlude()
                .on_mouse_down(MouseButton::Left, close())
                .on_mouse_down(MouseButton::Right, close())
                .on_mouse_down(MouseButton::Middle, close())
        } else {
            overlay
        };
        Some(
            overlay
                .child(div().absolute().inset_0().bg(hsla(p.overlay_soft)).opacity(scrim))
                .child(div().mt(px(125.0 - crate::transition::FLOATING_RISE * (1.0 - shown))).child(panel))
                .into_any_element(),
        )
    }

    /// The effect panel on the right (`SchemaDrivenEffectDialog` in the right sidebar), opening and closing with its
    /// transition. Closing, it is empty: the C# editor clears its
    /// content (`EffectsPanelContent = null`) as the sidebar closes.
    pub(crate) fn effect_panel(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.anim.effect_panel.visible() {
            return None;
        }
        let panel = match self.effect_panel_content(p, window, cx) {
            Some(panel) => panel,
            None => div().absolute().left_0().top_0().bottom_0().w(px(SIDEBAR_WIDTH)).bg(hsla(p.background_panel)).into_any_element(),
        };
        Some(crate::transition::sidebar(&self.anim.effect_panel, true, SIDEBAR_WIDTH, panel))
    }

    fn effect_panel_content(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.effects.session.as_ref()?;
        let def = session.def;
        let entity = cx.entity();
        let capsule = |text: String| {
            // `Border.capsule`: the accent gradient, 6,3 padding, 24px tall.
            div().h(px(24.0)).flex().items_center().px(px(6.0)).rounded(px(4.0)).bg(sharex_ui::accent_gradient(p)).text_color(hsla(p.accent_foreground)).child(text)
        };
        let mut rows = div().flex().flex_col();
        for (i, param) in def.params.iter().enumerate() {
            let value = session.values.get(i).clone();
            let label = param.label;
            let row: AnyElement = match (param.kind, value) {
                (ParamKind::Slider { min, max, tick, snap, .. }, Value::Number(v)) => {
                    let entity = entity.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .mb(px(10.0))
                        .child(div().flex().items_start().child(div().flex_1().child(label)).child(capsule(format_value(v))))
                        .child(
                            sharex_ui::slider::Slider::new(("effect-slider", i), v as f32, min as f32, max as f32)
                                .step(if snap { tick as f32 } else { 0.0 })
                                .width(250.0)
                                // A Fluent slider: 15px above and below its 20px thumb row (measured on ShareX: 52px).
                                // Measured on ShareX: 50px, which with the 24px capsule row gives its 88px rows.
                                .height(50.0)
                                .track_height(2.0)
                                .track(sharex_ui::slider::fluent_track(p))
                                .on_change(move |v, window, cx| {
                                    entity.update(cx, |this, cx| this.set_effect_value(i, Value::Number(v as f64), false, window, cx));
                                }),
                        )
                        .into_any_element()
                }
                (ParamKind::Toggle { .. }, Value::Bool(on)) => div()
                    .id(("effect-toggle", i))
                    .mb(px(10.0))
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    // The row is the `ToggleButton`: its pointer-over and pressed show on the switch.
                    .group(sharex_ui::form::SWITCH_GROUP)
                    .cursor_pointer()
                    .child(div().flex_1().child(label))
                    .child(sharex_ui::form::switch_pill(on, true, p))
                    .on_click(cx.listener(move |this, _, window, cx| this.set_effect_value(i, Value::Bool(!on), false, window, cx)))
                    .into_any_element(),
                (ParamKind::Choice { options, .. }, Value::Choice(selected)) => {
                    let open = session.choice_open == Some(i);
                    let labels: Vec<SharedString> = options.iter().map(|o| SharedString::from(*o)).collect();
                    let select = {
                        let entity = entity.clone();
                        std::rc::Rc::new(move |choice: usize, window: &mut Window, cx: &mut gpui::App| {
                            entity.update(cx, |this, cx| {
                                if let Some(s) = this.effects.session.as_mut() {
                                    s.choice_open = None;
                                }
                                this.set_effect_value(i, Value::Choice(choice), false, window, cx);
                                cx.notify();
                            })
                        })
                    };
                    let set_open = sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
                        if let Some(s) = this.effects.session.as_mut() {
                            s.choice_open = open.then_some(i);
                        }
                        cx.notify();
                    });
                    let nav = sharex_ui::combo::state(("effect-choice", i), window, cx);
                    let keys = sharex_ui::combo::ComboKeys::new(open, labels.clone(), Some(selected), set_open, {
                        let select = select.clone();
                        move |c, w, cx| select(c, w, cx)
                    });
                    let trigger = sharex_ui::form::combo_box(("effect-choice-box", i), options[selected], 250.0, true, open, p)
                        .w_full()
                        .h(px(40.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.effects.session.as_mut() {
                                s.choice_open = if s.choice_open == Some(i) { None } else { Some(i) };
                            }
                            cx.notify();
                        }));
                    let mut combo = div().relative().child(sharex_ui::combo::keyboard(trigger, &nav, keys, p, window, cx));
                    if open {
                        let list = sharex_ui::form::combo_list(("effect-choice-list", i), labels, selected, 250.0, nav.read(cx).list(), p, move |c, w, cx| select(c, w, cx));
                        combo = combo.child(div().absolute().top(px(42.0)).left_0().child(sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(list)).with_priority(3)));
                    }
                    div().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(div().h(px(LABEL_HEIGHT)).child(label)).child(combo).into_any_element()
                }
                (ParamKind::Color { .. }, Value::Color([r, g, b, a])) => {
                    let c = Rgba8 { r, g, b, a };
                    let open = session.picker.as_ref().is_some_and(|(pi, ..)| *pi == i);
                    // `ColorPickerDropdown`: the toolbar's 24px swatch and chevron in a 40px dropdown button.
                    // Sized to its content (62px on ShareX), not stretched across the panel.
                    let mut swatch = div().relative().flex().child(
                        sharex_ui::controls::DropdownButton::new(("effect-color", i), div().mr(px(6.0)).child(sharex_ui::controls::color_swatch(c, 24.0, 4.0, false, p)))
                            .min_width(62.0)
                            .open(open)
                            .on_click(cx.listener(move |this, _, window, cx| this.effect_picker(i, window, cx))),
                    );
                    if let Some((_, picker, _)) = session.picker.as_ref().filter(|(pi, ..)| *pi == i) {
                        // `ColorPickerDropdown`'s light dismiss: a press outside only closes it; the layer under it takes it.
                        let close = entity.downgrade();
                        swatch = swatch.child(sharex_ui::dismiss::window_layer("effect-color-dismiss", sharex_ui::dismiss::Kind::Popup, 2, window.viewport_size(), move |_, cx| {
                            let _ = close.update(cx, |this, cx| this.close_effect_picker(cx));
                        }));
                        swatch = swatch.child(
                            sharex_ui::dismiss::popup(
                                div().absolute().top(px(44.0)).left_0().child(
                                    div()
                                        .id("effect-color-popup")
                                        .occlude()
                                        .bg(hsla(p.background_panel))
                                        .border_1()
                                        .border_color(hsla(p.border))
                                        .rounded(px(8.0))
                                        .p(px(4.0))
                                        .child(picker.clone()),
                                ),
                            )
                            .with_priority(2),
                        );
                    }
                    div().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(div().h(px(LABEL_HEIGHT)).child(label)).child(swatch).into_any_element()
                }
                (ParamKind::Number { increment, .. }, Value::Number(v)) => {
                    let input = session.inputs.get(i).and_then(|x| x.as_ref()).map(|(s, _)| s.clone());
                    let step = |delta: f64, id: &'static str, icon: &'static str| {
                        div()
                            .id((id, i))
                            .w(px(34.0))
                            .h_full()
                            .border_l_1()
                            .border_color(hsla(p.border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(hsla(p.control_background_hover)))
                            .cursor_pointer()
                            .child(sharex_ui::icon(icon, 16.0, p.text))
                            .on_click(cx.listener(move |this, _, window, cx| this.set_effect_value(i, Value::Number(v + delta), true, window, cx)))
                    };
                    // `NumericUpDown`: 40px tall, the value centered in regular weight.
                    let field = sharex_ui::form::text_box_frame(true, p)
                        .h(px(40.0))
                        .pr(px(0.0))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .children(input.map(|state| div().flex_1().child(sharex_ui::text_menu::input(Input::new(&state).appearance(false).px_0().text_center(), &state))))
                        .child(sharex_ui::text_menu::keeps_press(div().h_full().flex()).child(step(increment, "effect-up", sharex_icons::app::CHEVRON_UP)).child(step(-increment, "effect-down", sharex_icons::app::CHEVRON_DOWN)));
                    div().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(div().h(px(LABEL_HEIGHT)).child(label)).child(field).into_any_element()
                }
                (ParamKind::Text { .. } | ParamKind::FilePath { .. }, Value::Text(_)) => {
                    let input = session.inputs.get(i).and_then(|x| x.as_ref()).map(|(s, _)| s.clone());
                    // `TextBox`: at least 40px tall.
                    let frame = match &input {
                        Some(state) => sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(state, cx), true, p),
                        None => sharex_ui::form::text_box_frame(true, p),
                    };
                    let field = frame.h(px(40.0)).flex_1().children(input.map(|state| sharex_ui::text_menu::input(Input::new(&state).appearance(false).px_0(), &state)));
                    let mut line = div().flex().items_center().child(field);
                    if matches!(param.kind, ParamKind::FilePath { .. }) {
                        line = line.child(
                            sharex_ui::form::compact_button(("effect-browse", i), tr(s::SchemaDrivenEffectDialog_BrowseEllipsis), true, p, {
                                let entity = entity.clone();
                                move |w, cx| entity.update(cx, |this, cx| this.browse_effect_file(i, w, cx))
                            })
                            .ml(px(8.0)),
                        );
                    }
                    div().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(div().h(px(LABEL_HEIGHT)).child(label)).child(line).into_any_element()
                }
                _ => div().into_any_element(),
            };
            rows = rows.child(row);
        }

        let buttons = div()
            .mt(px(16.0))
            .flex()
            .gap(px(8.0))
            .child(
                sharex_ui::dialog::button("effect-cancel", p)
                    .flex_1()
                    .child(tr(s::SchemaDrivenEffectDialog_Cancel))
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_effect(window, cx))),
            )
            .child(
                sharex_ui::dialog::primary_button("effect-apply", p)
                    .flex_1()
                    // `Button.active` keeps the button's border brush around the accent.
                    .border_color(hsla(p.border))
                    .child(tr(s::SchemaDrivenEffectDialog_Apply))
                    .on_click(cx.listener(|this, _, window, cx| this.apply_effect(window, cx))),
            );

        // The right sidebar's `ScrollViewer` (EditorView): vertical bar `Auto`, a wheel notch 50px.
        let scroll = sharex_ui::focus::keyed_scroll("effect-panel", window, cx);
        Some(
            div()
                .id("effect-panel")
                .occlude()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(SIDEBAR_WIDTH))
                .bg(hsla(p.background_panel))
                // `.right.open`: the border shows only while it is open.
                .when(self.anim.effect_panel.is_open(), |d| d.border_l_1())
                .border_color(hsla(p.border))
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .child(
                    div()
                        .w(px(250.0))
                        .m(px(16.0))
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .mb(px(8.0))
                                .pb(px(16.0))
                                // As the Background panel's title: the right sidebar's first TextBlock is 20px, normal
                                // weight, in the accent text color, with the icon at the content's 13px.
                                .child(div().mt(px(2.0)).child(sharex_ui::icon(def.icon, 13.0, p.text)))
                                .child(div().text_size(px(20.0)).font_weight(gpui::FontWeight::NORMAL).text_color(hsla(p.accent_text)).child(effect_name(def))),
                        )
                        .child(rows)
                        .child(buttons),
                )
                .vertical_scroll_bar(&scroll, cx)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_show_up_to_two_decimals() {
        assert_eq!(format_value(20.0), "20");
        assert_eq!(format_value(1.5), "1.5");
        assert_eq!(format_value(0.123), "0.12");
        assert_eq!(format_value(-0.001), "0");
        assert_eq!(format_value(-45.0), "-45");
    }

    #[test]
    fn groups_show_recent_and_favorites_first_and_hide_empty_ones() {
        let g = groups("", &["twirl".into(), "nope".into(), "TWIRL".into()], &[]);
        assert!(g[0].title.starts_with(&format!("{} (1)", tr(s::EffectBrowserPanel_Recent))));
        assert_eq!(g[0].effects[0].id, "twirl");
        assert!(g.iter().all(|g| !g.effects.is_empty()), "empty groups are hidden");
        let manipulations = g.iter().find(|g| !g.pinned).unwrap();
        assert_eq!(manipulations.effects.len(), 33, "the C# Manipulations group, Remove background included");
    }

    #[test]
    fn searching_keeps_matches_best_first() {
        let g = groups("rotate", &[], &[]);
        let ids: Vec<&str> = g.iter().flat_map(|g| g.effects.iter().map(|d| d.id)).collect();
        assert_eq!(ids.first(), Some(&"rotate_custom_angle"), "{ids:?}");
        assert!(ids.contains(&"rotate_180"));
        assert!(!ids.contains(&"twirl"));
    }

    #[test]
    fn recent_moves_to_the_top_and_keeps_ten() {
        let mut recent: Vec<String> = (0..10).map(|i| format!("e{i}")).collect();
        push_recent(&mut recent, "e5");
        assert_eq!(recent[0], "e5");
        assert_eq!(recent.len(), 10);
        push_recent(&mut recent, "new");
        assert_eq!(recent.len(), 10);
        assert_eq!(recent[0], "new");
    }

    #[test]
    fn favorites_toggle_by_id_and_old_ids() {
        let mut favorites = vec!["rotate_90".to_string()];
        toggle_favorite(&mut favorites, "rotate_90_clockwise");
        assert!(favorites.is_empty());
        toggle_favorite(&mut favorites, "twirl");
        assert_eq!(favorites, ["twirl"]);
    }
}
