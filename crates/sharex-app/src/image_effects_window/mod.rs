//! The Image effects window (`ShareX.ImageEffectsLib/Presentation/ImageEffectsWindow`, `ImageEffectsViewModel` and
//! `ImageEffectOptionsPanel`): the presets and their effects on the left, the selected effect's options in the
//! middle and a live preview of the selected preset on the right.
//!
//! The window edits the presets of the default task settings (`TaskSettingsImage.ImageEffectPresets`), or of a hotkey's
//! own image settings when Task settings opens it for that hotkey, in place, as the C# window edits the list it is
//! handed: every change is stored at once, and the settings are saved when it closes.
//! The effects themselves are `sharex_image_effects`; the presets model is `sharex_core::image_effects`.

pub mod model;
mod options;
mod packager;
mod render;
mod sample;

use sharex_core::files::file_name;
use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    px, size, App, AppContext, Context, Entity, ExternalPaths, FocusHandle, Focusable, KeyDownEvent, RenderImage, ScrollHandle,
    SharedString, Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use image::RgbaImage;
use model::{preset_display_name, EffectsModel};
use sharex_core::image_effects::{self as fx, ImageEffectPreset};
use sharex_core::settings::{HotkeyId, TaskSettings};
use sharex_l10n::{image_effects as s, tr};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::Theme;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use sharex_ui::text_undo::SetText as _;

/// `ImageEffectsWindowMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The presets alone (Task settings' Image effects configuration), on the sample image.
    Presets,
    /// Tools > Image effects: an image to try the presets on, saved or uploaded from the window.
    Tool,
    /// Before a capture's effects are applied (`ShowImageEffectsWindowAfterCapture`): Continue or Cancel.
    Editor,
}

/// `Links.ImageEffects`.
const IMAGE_EFFECTS_PAGE: &str = "https://getsharex.com/image-effects";

/// Where the presets the window edits are kept (`ImageSettingsReference`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The default task settings' image settings, stored as they change and saved when the window closes.
    Default,
    /// The image settings of this hotkey (Task settings for a hotkey that overrides them), stored and saved as the
    /// default ones are.
    Hotkey(HotkeyId),
    /// A workflow's own image settings: the changes are for this capture only.
    Unsaved,
}

impl Target {
    /// Whether the presets are kept in the settings (and saved), rather than for one capture only.
    fn is_stored(self) -> bool {
        self != Target::Unsaved
    }
}

/// The presets kept at `target`: the default task settings' (also for [`Target::Unsaved`], which never reads them), or
/// a hotkey's own (the defaults' while it has no image settings of its own).
fn stored_presets(target: Target, cx: &App) -> (Vec<ImageEffectPreset>, i32) {
    let state = AppState::get(cx);
    let image = match target {
        Target::Hotkey(i) => match state.hotkeys.by_id(i).and_then(|h| h.task_settings.image_settings.clone()) {
            Some(image) => image,
            None => state.config.default_task_settings.image(),
        },
        Target::Default | Target::Unsaved => state.config.default_task_settings.image(),
    };
    (image.image_effect_presets, image.selected_image_effect_preset)
}

/// `TaskHelpers.ApplyImageEffects`: with "Show image effects window after capture" the window first (Editor mode),
/// whose selected preset is then used whether it closed with Continue or Cancel, as in the C# app; then a random
/// preset (`UseRandomImageEffect`) or the selected one, applied off the UI thread. `done` gets the image, unchanged
/// without a preset, or `None` when the preset gives no image.
pub fn apply_after_capture(image: RgbaImage, task: &sharex_core::settings::TaskSettings, cx: &mut App, done: impl FnOnce(Option<RgbaImage>, &mut App) + 'static) {
    let settings = task.image();
    let target = target_of(task);
    let presets = settings.image_effect_presets.clone();
    let random = settings.use_random_image_effect;
    if settings.show_image_effects_window_after_capture {
        let shown = image.clone();
        let on_closed: OnClosed = Box::new(move |presets: Vec<ImageEffectPreset>, selected: usize, cx: &mut App| {
            apply_preset_index(image, &presets, selected as i32, random, cx, done);
        });
        open_with(Mode::Editor, Some(shown), String::new(), (presets, settings.selected_image_effect_preset), target, None, Some(on_closed), None, cx, |_, _| {});
        return;
    }
    apply_preset_index(image, &presets, settings.selected_image_effect_preset, random, cx, done);
}

/// The preset to apply: a random one (`RandomFast.Pick`), or the one at `selected` when there is one.
pub fn pick_preset(presets: &[ImageEffectPreset], selected: i32, random: bool) -> Option<&ImageEffectPreset> {
    if random {
        if presets.is_empty() {
            return None;
        }
        let len = i32::try_from(presets.len()).unwrap_or(i32::MAX);
        return presets.get(sharex_imaging::effects::skia::DotNetRandom::shared().next_max(len) as usize);
    }
    usize::try_from(selected).ok().and_then(|i| presets.get(i))
}

fn apply_preset_index(image: RgbaImage, presets: &[ImageEffectPreset], selected: i32, random: bool, cx: &mut App, done: impl FnOnce(Option<RgbaImage>, &mut App) + 'static) {
    let Some(preset) = pick_preset(presets, selected, random).cloned() else {
        done(Some(image), cx);
        return;
    };
    let work = sharex_ui::large_stack::spawn_opt("image-effects-preset", move || sharex_image_effects::apply_preset(&preset, &image));
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| done(result, cx));
    })
    .detach();
}

/// Counts the changes to the default task settings' presets, so every open window shows the same list: the C#
/// windows all edit one `List<ImageEffectPreset>`, where each window here keeps a copy and reloads it when another
/// window (or the After capture tasks menu) changed the stored one.
static PRESETS_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn presets_generation() -> u64 {
    PRESETS_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

/// Marks the stored presets as changed, for the open windows to reload them.
pub fn presets_changed() -> u64 {
    PRESETS_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

fn store_presets(target: Target, presets: &[ImageEffectPreset], selected: usize, cx: &mut App) -> u64 {
    let state = AppState::get_mut(cx);
    let task = match target {
        Target::Default => &mut state.config.default_task_settings,
        Target::Hotkey(i) => {
            let defaults = state.config.default_task_settings.clone();
            match state.hotkeys.by_id_mut(i) {
                Some(h) => {
                    h.task_settings.ensure_section("ImageSettings", &defaults);
                    &mut h.task_settings
                }
                None => return presets_generation(),
            }
        }
        Target::Unsaved => return presets_generation(),
    };
    write_presets(task, presets, selected);
    presets_changed()
}

/// Puts the presets and the selected index into `task`'s image settings, making them when it has none.
fn write_presets(task: &mut TaskSettings, presets: &[ImageEffectPreset], selected: usize) {
    let image = task.image_settings.get_or_insert_with(Default::default);
    image.image_effect_presets = presets.to_vec();
    image.selected_image_effect_preset = selected as i32;
}

/// Where a workflow's presets are kept: the default task settings' unless it has image settings of its own.
fn target_of(task: &TaskSettings) -> Target {
    if task.use_default_image_settings || task.image_settings.is_none() { Target::Default } else { Target::Unsaved }
}

/// `TaskHelpers.OpenImageEffects`: the image at `path`, or one picked in a file dialog, in the window in Tool mode,
/// with the presets of `task` (the default task settings without one), which Upload image also uses. Nothing opens
/// when no image is picked or it can't be read.
pub fn show_tool(path: Option<PathBuf>, task: Option<TaskSettings>, cx: &mut App) {
    match path {
        Some(path) => open_file(path, task, cx),
        None => {
            let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_file_types()), cx);
            cx.spawn(async move |cx| {
                if let Some(path) = receiver.await {
                    cx.update(|cx| open_file(path, task, cx));
                }
            })
            .detach();
        }
    }
}

/// Decodes the image off the UI thread, as the other tools do, then opens the window.
fn open_file(path: PathBuf, task: Option<TaskSettings>, cx: &mut App) {
    cx.spawn(async move |cx| match decode(path.clone()).await {
        Ok(img) => cx.update(|cx| open_decoded(img, &path, task, cx)),
        Err(e) => {
            log::error!("failed to open {} for image effects: {e:#}", path.display());
            cx.update(|cx| crate::message_box::show_over_active(crate::message_box::MessageBox::error(load_error(&e)), |_, _, _| {}, cx));
        }
    })
    .detach();
}

/// What to say when an image file can't be loaded.
fn load_error(e: &anyhow::Error) -> String {
    tr(sharex_l10n::image_editor::EditorView_FailedToLoadImageFileFormat).replace("{0}", &format!("{e:#}"))
}

/// `sharex_imaging::load_image` on a thread of its own: a large image takes a while to decode.
async fn decode(path: PathBuf) -> anyhow::Result<RgbaImage> {
    sharex_ui::large_stack::spawn("image-effects-load", move || sharex_imaging::load_image(&path)).await?
}

fn open_decoded(img: RgbaImage, path: &Path, task: Option<TaskSettings>, cx: &mut App) {
    let file_path = path.to_string_lossy().into_owned();
    match task {
        Some(task) if target_of(&task) == Target::Unsaved => {
            let image = task.image();
            open_with(Mode::Tool, Some(img), file_path, (image.image_effect_presets, image.selected_image_effect_preset), Target::Unsaved, Some(task), None, None, cx, |_, _| {});
        }
        task => {
            let presets = stored_presets(Target::Default, cx);
            open_with(Mode::Tool, Some(img), file_path, presets, Target::Default, task, None, None, cx, |_, _| {});
        }
    }
}

/// `TaskHelpers.OpenImageEffectsSingleton(taskSettings)`: the presets on the sample image, those of the default task
/// settings or, with `hotkey`, that hotkey's own (Task settings' Image effects configuration...).
/// One presets window at a time (`ImageEffectsIntegration`'s `_singletonWindow`): opening it again brings that one
/// forward.
pub fn show_presets(hotkey: Option<HotkeyId>, cx: &mut App) {
    open_presets(hotkey, None, cx);
}

/// The open presets window, if any.
#[derive(Default)]
struct PresetsWindow(Option<gpui::WindowHandle<ImageEffectsWindow>>);
impl gpui::Global for PresetsWindow {}

/// `ShowPresetWindow(presets, ..., importJson)`: the open presets window, or a new one, with the preset of `import`
/// added.
fn open_presets(hotkey: Option<HotkeyId>, import: Option<String>, cx: &mut App) {
    if let Some(handle) = cx.try_global::<PresetsWindow>().and_then(|w| w.0) {
        let import = import.clone();
        let reused = handle.update(cx, |view, window, cx| {
            if let Some(json) = &import {
                view.import_preset(json, window, cx);
            }
            window.activate_window();
        });
        if reused.is_ok() {
            return;
        }
    }
    // A request while the window is opening brings it forward, and imports its preset, once it is open.
    let joined_import = import.clone();
    let Some(opening) = sharex_ui::single_window::begin_with("image effects presets", cx, move |handle: &gpui::WindowHandle<ImageEffectsWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| {
            if let Some(json) = &joined_import {
                view.import_preset(json, window, cx);
            }
            window.activate_window();
        });
    }) else {
        return;
    };
    let target = hotkey.map_or(Target::Default, Target::Hotkey);
    let presets = stored_presets(target, cx);
    open_with(Mode::Presets, None, String::new(), presets, target, None, None, Some(opening), cx, move |handle, cx| {
        if let Some(json) = import {
            let _ = handle.update(cx, |view, window, cx| view.import_preset(&json, window, cx));
        }
    });
}

/// `TaskHelpers.ImportImageEffect`: a `.sxie` package from the command line (`-ImageEffect`, which opening the file
/// runs): its images go to the image effects folder and its preset to the presets window of the default task settings.
/// When the after capture tasks don't add image effects, it asks whether they should.
pub fn import_package_file(path: &Path, cx: &mut App) {
    let folder = AppState::get(cx).paths.image_effects_folder();
    let json = match sharex_image_effects::package::extract(path, &folder) {
        Ok(Some(json)) => json,
        Ok(None) => return,
        Err(e) => {
            // `ex.ShowError(false)`.
            log::error!("importing image effect {} failed: {e:#}", path.display());
            crate::message_box::show_error(format!("{e:#}"), "ShareX".into(), |_| {}, cx);
            return;
        }
    };
    open_presets(None, Some(json), cx);
    if !AppState::get(cx).config.default_task_settings.after_capture_job.contains(sharex_core::AfterCaptureTasks::AddImageEffects) {
        crate::message_box::show(enable_image_effects_box(), None, |result, _, cx| {
            if result == crate::message_box::DialogResult::Yes {
                let state = AppState::get_mut(cx);
                state.config.default_task_settings.after_capture_job.set(sharex_core::AfterCaptureTasks::AddImageEffects, true);
                state.save();
                crate::main_window::refresh(cx);
            }
        }, cx);
    }
}

/// The question [`import_package_file`] asks.
fn enable_image_effects_box() -> crate::message_box::MessageBox {
    use crate::message_box::{Buttons, Icon, MessageBox};
    use sharex_l10n::main as m;
    MessageBox::new(tr(m::WouldYouLikeToEnableImageEffects), "ShareX", Buttons::YesNo).icon(Icon::Question)
}

/// What runs when an Editor mode window closes: the presets as edited and the selected one.
type OnClosed = Box<dyn FnOnce(Vec<ImageEffectPreset>, usize, &mut App)>;

/// Whether the window focuses Continue as it opens: after a capture (Editor mode) only.
fn focuses_continue(mode: Mode) -> bool {
    mode == Mode::Editor
}

/// Opens the window in `mode`; GPUI opens it asynchronously, and `on_open` runs with it once it is open.
#[allow(clippy::too_many_arguments)]
fn open_with(
    mode: Mode,
    source: Option<RgbaImage>,
    file_path: String,
    presets: (Vec<ImageEffectPreset>, i32),
    target: Target,
    task: Option<TaskSettings>,
    on_closed: Option<OnClosed>,
    // The presets window exists once: its pending open ([`sharex_ui::single_window`]).
    single: Option<sharex_ui::single_window::Opening<gpui::WindowHandle<ImageEffectsWindow>>>,
    cx: &mut App,
    on_open: impl FnOnce(gpui::WindowHandle<ImageEffectsWindow>, &mut App) + 'static,
) {
    // Width 1180, Height 760, MinWidth 1040, MinHeight 620, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1180.0), px(760.0)), cx);
    let title = SharedString::from(tr(s::ImageEffectsWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(1040.0), px(620.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    // Kept here too, so a window that fails to open still hands the presets back and the capture goes on.
    let pending = std::rc::Rc::new(std::cell::RefCell::new(on_closed));
    let fallback = (presets.0.clone(), presets.1.max(0) as usize);
    let handed = pending.clone();
    let opened = cx.open_window(options, move |window, cx| {
        if mode == Mode::Presets {
            // Kept as the window opens, so that a second request finds it open.
            cx.set_global(PresetsWindow(window.window_handle().downcast()));
        }
        window.set_window_title(&title);
        let on_closed = handed.borrow_mut().take();
        cx.new(|cx| ImageEffectsWindow::new(mode, source, file_path, presets, target, task, on_closed, window, cx))
    });
    let finish = move |opened: anyhow::Result<gpui::WindowHandle<ImageEffectsWindow>>, cx: &mut App| match opened {
        Ok(handle) => on_open(handle, cx),
        Err(e) => {
            log::error!("opening the Image effects window failed: {e:#}");
            if let Some(on_closed) = pending.borrow_mut().take() {
                on_closed(fallback.0, fallback.1, cx);
            }
        }
    };
    match single {
        Some(opening) => opening.when_open(opened, cx, finish),
        None => sharex_ui::when_open(opened, cx, finish),
    }
}

/// The preview: the image the selected preset made.
struct Preview {
    image: Arc<RenderImage>,
    rgba: Arc<RgbaImage>,
    width: u32,
    height: u32,
}

/// A combo box of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComboId {
    Preset,
    /// An enum property's, by its row in the options panel.
    Enum(usize),
    /// The gradient editor's direction.
    GradientMode,
}

impl ComboId {
    fn id(self) -> SharedString {
        match self {
            ComboId::Preset => "effects-preset".into(),
            ComboId::Enum(row) => format!("effects-enum-{row}").into(),
            ComboId::GradientMode => "effects-gradient-mode".into(),
        }
    }
}

pub struct ImageEffectsWindow {
    mode: Mode,
    model: EffectsModel,
    source: Arc<RgbaImage>,
    file_path: String,
    /// Counts the images asked for: one that takes longer to load than one asked for after it is dropped.
    load_version: u64,
    preset_name: Entity<InputState>,
    effect_name: Entity<InputState>,
    /// The editors of the selected effect's properties.
    editors: Vec<options::Editor>,
    /// While the window writes into its own text boxes, so their change events don't write back.
    syncing: bool,
    /// `ValidationText`: why the last typed value was refused.
    validation: String,
    open_combo: Option<ComboId>,
    picker: Option<options::OpenPicker>,
    gradient: Option<options::GradientEdit>,
    add_menu: Option<Entity<FlyoutMenu>>,
    preview: Option<Preview>,
    preview_version: u64,
    preview_task: Option<Task<()>>,
    busy: bool,
    /// `ErrorMessage`: why the preview failed, or Package preset's "Enter a preset name".
    error: String,
    focus: FocusHandle,
    list_focus: FocusHandle,
    /// Editor mode's Continue button, focused as the window opens.
    pub(super) continue_focus: FocusHandle,
    list_scroll: ScrollHandle,
    target: Target,
    /// The workflow Upload image runs with (the default task settings without one).
    task: Option<TaskSettings>,
    /// The [`presets_generation`] this window's presets were last stored or loaded at.
    seen_generation: u64,
    on_closed: Option<OnClosed>,
    _subscriptions: Vec<Subscription>,
}

impl ImageEffectsWindow {
    #[allow(clippy::too_many_arguments)]
    fn new(
        mode: Mode,
        source: Option<RgbaImage>,
        file_path: String,
        (presets, selected): (Vec<ImageEffectPreset>, i32),
        target: Target,
        task: Option<TaskSettings>,
        on_closed: Option<OnClosed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let model = EffectsModel::new(presets, selected);
        let source = Arc::new(source.unwrap_or_else(|| sample::sample_image(&Theme::get(cx).palette)));
        // Their placeholders are `fields::watermark`s, in the Fluent placeholder colour (the kit's own is not).
        let preset_name = cx.new(|cx| InputState::new(window, cx));
        let effect_name = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            // `PresetName`.
            cx.subscribe_in(&preset_name, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) && !this.syncing {
                    let name = state.read(cx).value().to_string();
                    if let Some(preset) = this.model.preset_mut() {
                        preset.name = name;
                        this.store(cx);
                        cx.notify();
                    }
                }
            }),
            // `EffectName`: the list shows it instead of the effect's own name.
            cx.subscribe_in(&effect_name, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) && !this.syncing {
                    let name = state.read(cx).value().to_string();
                    if let Some(effect) = this.model.effect_mut() {
                        effect.set_custom_name(&name);
                        this.store(cx);
                        cx.notify();
                    }
                }
            }),
            // Saved when the window closes, as ShareX saves its settings; an Editor mode window then hands its
            // presets back (`ImageEffectsDialogResult`).
            cx.on_release(|this: &mut Self, cx| {
                if this.target.is_stored() {
                    AppState::get_mut(cx).save();
                }
                if let Some(on_closed) = this.on_closed.take() {
                    let presets = std::mem::take(&mut this.model.presets);
                    on_closed(presets, this.model.selected_preset_index(), cx);
                }
            }),
        ];
        let mut this = Self {
            mode,
            model,
            source,
            file_path,
            load_version: 0,
            preset_name,
            effect_name,
            editors: Vec::new(),
            syncing: false,
            validation: String::new(),
            open_combo: None,
            picker: None,
            gradient: None,
            add_menu: None,
            preview: None,
            preview_version: 0,
            preview_task: None,
            busy: false,
            error: String::new(),
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            continue_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            target,
            task,
            seen_generation: presets_generation(),
            on_closed,
            _subscriptions: subscriptions,
        };
        // `Opened`: after a capture Continue takes the focus (fd0a8ff0a), so Enter continues; a plain `Focus()`, so
        // without the adorner. The other modes keep the window's own focus.
        if focuses_continue(mode) {
            window.focus(&this.continue_focus, cx);
        }
        this.preset_changed(window, cx);
        // `InitializeAsync`: the first preview at once.
        this.refresh_preview(Duration::ZERO, window, cx);
        this
    }

    /// Writes the presets back to the task settings.
    fn store(&mut self, cx: &mut App) {
        if self.target.is_stored() {
            self.seen_generation = store_presets(self.target, &self.model.presets, self.model.selected_preset_index(), cx);
        }
    }

    /// Takes the stored presets again when another window or the After capture tasks menu changed them.
    pub(super) fn reload_if_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.target.is_stored() || self.seen_generation == presets_generation() {
            return;
        }
        self.seen_generation = presets_generation();
        let (presets, selected) = stored_presets(self.target, cx);
        let effect = self.model.selected_effect_index();
        self.model = EffectsModel::new(presets, selected);
        self.model.select_effect(effect.or(self.model.selected_effect_index()));
        let name = self.model.preset().map(|p| p.name.clone()).unwrap_or_default();
        self.set_input(&self.preset_name.clone(), name, window, cx);
        self.effect_changed(window, cx);
        self.queue_preview(window, cx);
    }

    fn set_input(&mut self, state: &Entity<InputState>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if state.read(cx).value() != text.as_str() {
            self.syncing = true;
            state.set_text(text, window, cx);
            self.syncing = false;
        }
    }

    /// `OnSelectedPresetChanged`: its name in the box, its effects in the list, and a new preview. With none selected
    /// the box is empty and the preview stays.
    fn preset_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.model.preset().map(|p| p.name.clone()).unwrap_or_default();
        self.set_input(&self.preset_name.clone(), name, window, cx);
        self.effect_changed(window, cx);
        self.store(cx);
        self.queue_preview(window, cx);
    }

    /// `OnSelectedEffectChanged`: its custom name in the box and its options in the middle panel.
    fn effect_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.model.effect().map(|e| e.custom_name().to_string()).unwrap_or_default();
        self.set_input(&self.effect_name.clone(), name, window, cx);
        self.picker = None;
        self.gradient = None;
        self.open_combo = None;
        self.validation.clear();
        self.rebuild_editors(window, cx);
        cx.notify();
    }

    /// An effect's options changed (`EffectOptionsChanged`): stored, and a new preview.
    fn options_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store(cx);
        self.queue_preview(window, cx);
        cx.notify();
    }

    /// The presets or effects changed (a button of the two panels): stored, and a new preview.
    fn list_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error.clear();
        self.effect_changed(window, cx);
        self.options_changed(window, cx);
    }

    /// `QueuePreview`: 100ms after the last change.
    fn queue_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_preview(Duration::from_millis(100), window, cx);
    }

    fn set_preview(&mut self, preview: Option<Preview>, window: &mut Window) {
        if let Some(old) = std::mem::replace(&mut self.preview, preview) {
            let _ = window.drop_image(old.image);
        }
    }

    /// `UpdatePreviewAsync`: the selected preset on a copy of the image, off the UI thread; the title shows the
    /// result's size and how long it took. A newer refresh replaces this one. With no preset selected nothing
    /// happens: the preview and the title stay, and one already on its way still lands (and clears the busy bar).
    fn refresh_preview(&mut self, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preset) = self.model.preset().cloned() else { return };
        self.preview_version += 1;
        let version = self.preview_version;
        let source = self.source.clone();
        self.busy = true;
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let started = Instant::now();
            let result = sharex_ui::large_stack::spawn_opt("image-effects-preview", move || {
                let out = sharex_image_effects::apply_preset(&preset, &source)?;
                let (w, h) = out.dimensions();
                let image = crate::image_preview::preview_texture(&out);
                Some(Preview { image, rgba: Arc::new(out), width: w, height: h })
            })
            .await;
            let elapsed = started.elapsed().as_millis();
            let _ = this.update_in(cx, |this, window, cx| {
                if this.preview_version != version {
                    return;
                }
                this.busy = false;
                match result {
                    Some(preview) => {
                        let title = tr(s::ImageEffectsWindow_Title_with_preview)
                            .replace("{0}", tr(s::ImageEffectsWindow_Title))
                            .replace("{1}", &preview.width.to_string())
                            .replace("{2}", &preview.height.to_string())
                            .replace("{3}", &elapsed.to_string());
                        window.set_window_title(&title);
                        this.error.clear();
                        this.set_preview(Some(preview), window);
                    }
                    // `ApplyEffects` returned null, or an effect failed: the old preview stays, with why.
                    None => this.error = tr(s::ImageEffectsWindow_Apply_failed).into(),
                }
                cx.notify();
            });
        }));
    }

    fn rebuild_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors = options::build(self.model.effect(), window, cx);
    }

    fn with_effect(&mut self, f: impl FnOnce(&mut fx::PresetEffect), window: &mut Window, cx: &mut Context<Self>) {
        if let Some(effect) = self.model.effect_mut() {
            f(effect);
            self.validation.clear();
            self.options_changed(window, cx);
        }
    }

    // The Presets panel's buttons.

    fn command(&mut self, f: impl FnOnce(&mut EffectsModel), window: &mut Window, cx: &mut Context<Self>) {
        f(&mut self.model);
        self.list_changed(window, cx);
    }

    fn select_preset(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_combo = None;
        if Some(index) != self.model.selected_preset() {
            self.model.select_preset(index);
            self.error.clear();
            self.preset_changed(window, cx);
        }
        cx.notify();
    }

    fn preset_command(&mut self, f: impl FnOnce(&mut EffectsModel), window: &mut Window, cx: &mut Context<Self>) {
        f(&mut self.model);
        self.error.clear();
        self.preset_changed(window, cx);
    }

    fn select_effect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.selected_effect_index() != Some(index) {
            self.model.select_effect(Some(index));
            self.effect_changed(window, cx);
        }
    }

    /// `OnClearEffectsClick`: asks first (`ImageEffectsConfirmationWindow`).
    fn ask_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let mb = sharex_ui::message_box::MessageBox::new(
            tr(s::ImageEffectsWindow_Clear_confirmation),
            tr(s::ImageEffectsConfirmationWindow_Title),
            sharex_ui::message_box::Buttons::YesNo,
        );
        sharex_ui::message_box::show(
            mb,
            Some(window),
            move |result, _, cx| {
                if result == sharex_ui::message_box::DialogResult::Yes {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.command(EffectsModel::clear_effects, window, cx));
                    });
                }
            },
            cx,
        );
    }

    /// The Add effect menu (`OnAddEffectClick`): the effect groups, each a submenu of its effects.
    fn open_add_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let close = view.clone();
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                "effects-add-menu",
                move |_| {
                    fx::EffectGroup::ALL
                        .into_iter()
                        .map(|group| {
                            let view = view.clone();
                            let name = sharex_l10n::tr_name(s::CATALOG, &format!("ImageEffectCategory_{}", group.key())).unwrap_or(group.key());
                            FlyoutEntry::parent(name, "", move |_| {
                                fx::EFFECTS
                                    .iter()
                                    .filter(|d| d.group == group)
                                    .map(|def| {
                                        let view = view.clone();
                                        FlyoutEntry::item(fx::effect_name(def), "", move |cx| {
                                            let _ = handle.update(cx, |_, window, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.add_menu = None;
                                                    this.command(|m| m.add_effect(def), window, cx);
                                                });
                                            });
                                        })
                                    })
                                    .collect()
                            })
                        })
                        .collect()
                },
                move |_, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.add_menu = None;
                        cx.notify();
                    });
                },
            )
        });
        self.add_menu = Some(menu);
        cx.notify();
    }

    // The bottom buttons.

    /// `LoadFileCommand`: another image from a file dialog.
    fn load_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_file_types()), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.load_image_file(&path, window, cx));
            }
        })
        .detach();
    }

    /// `LoadImageFile`: an image file that can't be read leaves the image as it is, and the window says why.
    fn load_image_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        self.load_version += 1;
        let version = self.load_version;
        cx.spawn_in(window, async move |this, cx| {
            let loaded = decode(path.clone()).await;
            let _ = this.update_in(cx, |this, window, cx| match loaded {
                _ if this.load_version != version => {}
                Ok(img) => this.replace_source(img, path.to_string_lossy().into_owned(), window, cx),
                Err(e) => {
                    log::error!("failed to open {} for image effects: {e:#}", path.display());
                    this.error = load_error(&e);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn replace_source(&mut self, image: RgbaImage, file_path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.source = Arc::new(image);
        self.file_path = file_path;
        self.queue_preview(window, cx);
        cx.notify();
    }

    /// `LoadClipboardCommand`.
    fn load_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_version += 1;
        let version = self.load_version;
        cx.spawn_in(window, async move |this, cx| {
            if let Some(image) = sharex_core::clipboard_read::read_image().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.load_version == version {
                        this.replace_source(image, String::new(), window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// The selected preset applied to the image (`ApplySelectedPresetAsync`), off the UI thread; `None` with no preset
    /// selected.
    fn apply_selected(&self) -> Option<sharex_ui::large_stack::LargeStackOptionTask<RgbaImage>> {
        let preset = self.model.preset().cloned()?;
        let source = self.source.clone();
        Some(sharex_ui::large_stack::spawn_opt("image-effects-apply", move || sharex_image_effects::apply_preset(&preset, &source)))
    }

    /// Says that the selected preset gave no image to save or upload.
    fn apply_failed(&mut self, cx: &mut Context<Self>) {
        self.error = tr(s::ImageEffectsWindow_Apply_failed).into();
        cx.notify();
    }

    /// `SaveCommand`: the result saved where the save dialog says, as the extension there says. With no preset
    /// selected there is no result, and no dialog.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.apply_selected() else { return };
        // `HelpersOptions.LastSaveDirectory` while it exists, else the image's own folder.
        let start = sharex_core::paths::last_save_directory()
            .or_else(|| Path::new(&self.file_path).parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf))
            .unwrap_or_else(|| AppState::get(cx).screenshots_folder());
        let name = Path::new(&self.file_path).file_name().map(|n| n.to_string_lossy().into_owned());
        // `SaveImageFileDialog`: the image formats (`SaveImageFilter`).
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&start, name.as_deref(), &sharex_ui::save_dialog::image_types(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = receiver.await else { return };
            let Some(image) = result.await else {
                let _ = this.update(cx, |this, cx| this.apply_failed(cx));
                return;
            };
            // A name without an image extension is saved as PNG.
            if image::ImageFormat::from_path(&path).is_err() {
                let name = format!("{}.png", file_name(&path));
                path.set_file_name(name);
            }
            let target = path.clone();
            let saved = sharex_ui::large_stack::spawn_fallible("image-effects-save", move || sharex_tools::image_converter::save_image(&image, &target)).await;
            let _ = this.update(cx, |this, cx| {
                match saved {
                    Ok(()) => {
                        if let Some(folder) = path.parent() {
                            sharex_core::paths::set_last_save_directory(folder);
                        }
                        this.file_path = path.to_string_lossy().into_owned()
                    }
                    Err(e) => this.error = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `UploadCommand`: the result through the workflow's image task (`UploadManager.RunImageTask`).
    fn upload(&mut self, cx: &mut Context<Self>) {
        let Some(result) = self.apply_selected() else { return };
        let task = self.task.clone();
        // Not of the window, which may be closed before the effects are done.
        cx.spawn(async move |this, cx| match result.await {
            Some(image) => cx.update(|cx| {
                let task = task.unwrap_or_else(|| AppState::get(cx).default_task_settings());
                crate::tasks::run_capture_task(image, Default::default(), task, cx);
            }),
            None => {
                let _ = this.update(cx, |this, cx| this.apply_failed(cx));
            }
        })
        .detach();
    }

    /// `PackagePresetCommand`: the preset needs a name first.
    fn package(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preset) = self.model.preset().cloned() else { return };
        if preset.name.trim().is_empty() {
            self.error = tr(s::ImageEffectsWindow_Enter_preset_name).to_string();
            cx.notify();
            return;
        }
        self.error.clear();
        let folder = AppState::get(cx).paths.image_effects_folder();
        packager::show(&preset, folder, sharex_ui::window_place::owner_place(window, cx), cx);
        cx.notify();
    }

    /// Continue and Close both close the window: the selected preset is used either way.
    fn close(&mut self, window: &mut Window) {
        window.remove_window();
    }

    /// `OnPreviewPointerPressed`: the preview in the image viewer.
    fn open_preview(&self, cx: &mut Context<Self>) {
        if let Some(preview) = &self.preview {
            let name = if self.file_path.trim().is_empty() {
                tr(s::ImageEffectsWindow_Preview_name).to_string()
            } else {
                file_name(&self.file_path)
            };
            crate::image_viewer::show_image(preview.rgba.clone(), Some(name), cx);
        }
    }

    /// `OnWindowKeyDown`: Delete removes the selected effect, F5 refreshes the preview, Escape closes.
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        match sharex_ui::keys::key_name(&e.keystroke) {
            "delete" if self.model.effect().is_some() && !self.typing(window, cx) => self.command(EffectsModel::remove_effect, window, cx),
            "f5" => self.refresh_preview(Duration::ZERO, window, cx),
            "escape" if self.open_combo.is_none() && self.picker.is_none() && self.gradient.is_none() && self.add_menu.is_none() => {
                self.close(window)
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Whether a text box has the keyboard focus, so Delete edits its text.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        let inputs = [&self.preset_name, &self.effect_name].into_iter().chain(self.editors.iter().flat_map(|e| e.inputs.iter()));
        inputs.into_iter().any(|s| s.read(cx).focus_handle(cx).is_focused(window))
    }

    /// `OnDrop`: a `.sxie` package adds its preset; in Tool mode an image file replaces the image.
    fn on_drop(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths.paths() {
            if self.mode == Mode::Tool && sharex_core::files::is_image_file(path) {
                self.load_image_file(path, window, cx);
                break;
            }
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sxie")) {
                self.import_package(path, window, cx);
            }
        }
    }

    /// `ImageEffectPackager.ExtractPackage` then `ImportPreset`.
    pub(crate) fn import_package(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let folder = AppState::get(cx).paths.image_effects_folder();
        match sharex_image_effects::package::extract(path, &folder) {
            Ok(None) => {}
            Ok(Some(json)) => self.import_preset(&json, window, cx),
            Err(e) => {
                log::error!("failed to extract {}: {e:#}", path.display());
                self.error = format!("{e:#}");
                cx.notify();
            }
        }
    }

    /// `ImportPreset`: the preset of a package's JSON, its image paths kept only inside the image effects folder.
    pub(crate) fn import_preset(&mut self, json: &str, window: &mut Window, cx: &mut Context<Self>) {
        let folder = AppState::get(cx).paths.image_effects_folder();
        match serde_json::from_str::<ImageEffectPreset>(json) {
            Ok(mut preset) => {
                sharex_image_effects::package::sanitize_imported(&mut preset, &folder);
                if self.model.import_preset(preset) {
                    self.preset_changed(window, cx);
                }
            }
            Err(e) => {
                self.error = e.to_string();
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_takes_the_focus_after_a_capture_only() {
        assert!(focuses_continue(Mode::Editor));
        assert!(!focuses_continue(Mode::Tool));
        assert!(!focuses_continue(Mode::Presets));
    }

    #[test]
    fn the_result_saves_as_jpeg_and_bmp() {
        let dir = sharex_test_support::temp_dir("effects-save");
        let image = RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 128]));
        for name in ["a.jpg", "a.bmp", "a.png"] {
            let path = dir.join(name);
            sharex_imaging::save_image(&image, &path).unwrap();
            assert_eq!(image::open(&path).unwrap().width(), 4, "{name}");
        }
    }

    #[test]
    fn importing_a_package_asks_to_turn_on_image_effects() {
        let mb = enable_image_effects_box();
        assert_eq!(mb.text, "Would you like to enable image effects?

You can later disable it from \"After capture tasks\" menu.");
        assert_eq!((mb.caption.as_str(), mb.buttons, mb.icon), ("ShareX", crate::message_box::Buttons::YesNo, crate::message_box::Icon::Question));
    }

    fn named(name: &str) -> ImageEffectPreset {
        ImageEffectPreset { name: name.into(), ..Default::default() }
    }

    #[test]
    fn only_settings_targets_store_their_presets() {
        assert!(Target::Default.is_stored());
        assert!(Target::Hotkey(sharex_core::settings::HotkeySettings::default().id().unwrap()).is_stored());
        assert!(!Target::Unsaved.is_stored());
    }

    #[test]
    fn presets_are_written_into_the_image_settings() {
        // A hotkey's image settings, copied from the defaults by `ensure_section` first, or made when missing.
        let mut task = TaskSettings { image_settings: None, ..Default::default() };
        write_presets(&mut task, &[named("a"), named("b")], 1);
        let image = task.image();
        assert_eq!(image.image_effect_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(image.selected_image_effect_preset, 1);
    }

    #[test]
    fn the_selected_preset_is_applied_when_it_exists() {
        let presets = vec![named("a"), named("b")];
        assert_eq!(pick_preset(&presets, 1, false).map(|p| p.name.as_str()), Some("b"));
        // `IsValidIndex`: out of range or negative applies nothing.
        assert!(pick_preset(&presets, 2, false).is_none());
        assert!(pick_preset(&presets, -1, false).is_none());
        assert!(pick_preset(&[], 0, false).is_none());
    }

    #[test]
    fn a_random_preset_is_one_of_them() {
        let presets = vec![named("a"), named("b"), named("c")];
        for _ in 0..20 {
            let picked = pick_preset(&presets, 99, true).map(|p| p.name.clone()).unwrap();
            assert!(["a", "b", "c"].contains(&picked.as_str()));
        }
        assert!(pick_preset(&[], 0, true).is_none());
    }

    #[test]
    fn the_help_link_is_the_image_effects_page() {
        assert_eq!(IMAGE_EFFECTS_PAGE, "https://getsharex.com/image-effects");
    }
}
