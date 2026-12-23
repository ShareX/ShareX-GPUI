//! The Background remover window (`ShareX.Tools/Tools/BackgroundRemover/BackgroundRemoverWindow.axaml`,
//! `BackgroundRemoverViewModel`): an image, an ONNX model from the models folder and a device; the result is compared
//! with the original on the comparison slider and saved as PNG or WebP. The model runs in
//! `sharex_background_remover`, off the UI thread; the options are the task's tools settings
//! (`ToolsSettingsReference.BackgroundRemoverOptions`), saved as they change.

use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::tool_style::panel;
use crate::comparison_slider::{ComparisonSlider, SliderImage};
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, Context, CursorStyle, Entity, ExternalPaths,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window,
};
use image::RgbaImage;
use sharex_background_remover::{Device, Model, Service};
use sharex_core::settings::task::{BackgroundRemovalDevice, BackgroundRemoverOptions};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{image_editor as ie, tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_frame, button_icon, button_text, ButtonContent};
use sharex_ui::{dialog, fields, form, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GUIDE_URL: &str = "https://getsharex.com/docs/background-remover";
/// `DefaultNotificationDuration`.
const NOTIFICATION_DURATION: Duration = Duration::from_millis(2400);
/// How long an error stays: a reason takes longer to read than "Image saved.".
const ERROR_DURATION: Duration = Duration::from_secs(8);

/// `TaskHelpers.OpenBackgroundRemover`: a new window with the task's options and the models folder.
pub fn show(task: &TaskSettings, cx: &mut App) {
    // Width 1080, Height 720, MinWidth 760, MinHeight 520, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1080.0), px(720.0)), cx);
    let title = SharedString::from(tr(t::BackgroundRemoverWindow_ShareX_Background_Remover));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(520.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let task = task.clone();
    let folder = AppState::get(cx).paths.models_folder();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| BackgroundRemoverWindow::new(task, folder, window, cx))
    });
    sharex_ui::open_detached(opened, "Background remover", cx);
}

fn stored_options(task: &TaskSettings, cx: &App) -> BackgroundRemoverOptions {
    AppState::get(cx).tools_owner(task).tools().background_remover_options
}

fn update_options(task: &TaskSettings, cx: &mut App, change: impl FnOnce(&mut BackgroundRemoverOptions)) {
    let settings = AppState::get_mut(cx).tools_owner_mut(task);
    change(&mut settings.tools_settings.get_or_insert_with(Default::default).background_remover_options);
}

fn to_device(d: BackgroundRemovalDevice) -> Device {
    match d {
        BackgroundRemovalDevice::Auto => Device::Auto,
        BackgroundRemovalDevice::GPU => Device::GPU,
        BackgroundRemovalDevice::CPU => Device::CPU,
    }
}

fn from_device(d: Device) -> BackgroundRemovalDevice {
    match d {
        Device::Auto => BackgroundRemovalDevice::Auto,
        Device::GPU => BackgroundRemovalDevice::GPU,
        Device::CPU => BackgroundRemovalDevice::CPU,
    }
}

/// `LocalizedDisplayConverter` for the devices.
fn device_name(d: Device) -> &'static str {
    match d {
        Device::Auto => tr(t::LocalizedDisplayConverter_Automatic),
        Device::GPU => tr(t::LocalizedDisplayConverter_GPU),
        Device::CPU => tr(t::LocalizedDisplayConverter_CPU),
    }
}

/// `RefreshModels`: the model picked before (by file name, ignoring case), else the first.
pub(crate) fn pick_model(models: &[Model], remembered: &str) -> Option<usize> {
    if models.is_empty() {
        return None;
    }
    Some(models.iter().position(|m| m.file_name.eq_ignore_ascii_case(remembered)).unwrap_or(0))
}

/// `SaveImageAsync`: a PNG or WebP source is overwritten; anything else asks where to save.
pub(crate) fn saves_over_source(source: Option<&Path>) -> bool {
    source.and_then(|p| p.extension()).and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("webp"))
}

/// `SaveImageAsAsync`'s `FileTypeChoices`: PNG, then WebP.
fn save_types() -> Vec<sharex_ui::save_dialog::FileType> {
    vec![sharex_ui::save_dialog::FileType::new("PNG", &["png"]), sharex_ui::save_dialog::FileType::new("WebP", &["webp"])]
}

/// `SaveImageAsAsync`'s suggested name: "name-output.png", or "image-output.png" without a source.
pub(crate) fn suggested_name(source: Option<&Path>) -> String {
    match source.and_then(|p| p.file_stem()) {
        Some(stem) => format!("{}-output.png", stem.to_string_lossy()),
        None => "image-output.png".to_owned(),
    }
}

/// `SaveImageToFile`: WebP for a `.webp` path, else PNG whatever the extension (a name with none gets `.png`, the
/// picker's `DefaultExtension`).
pub(crate) fn save_result(image: &RgbaImage, path: &Path) -> anyhow::Result<PathBuf> {
    let mut path = path.to_path_buf();
    if path.extension().is_none() {
        path.set_extension("png");
    }
    let webp = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("webp"));
    let format = if webp { image::ImageFormat::WebP } else { image::ImageFormat::Png };
    sharex_imaging::save_image_as(image, &path, format)?;
    Ok(path)
}

struct Notification {
    text: String,
    icon: &'static str,
    version: u64,
}

pub struct BackgroundRemoverWindow {
    task: TaskSettings,
    models_folder: PathBuf,
    models: Vec<Model>,
    selected_model: Option<usize>,
    device: Device,
    image_path: Option<PathBuf>,
    source: Option<Arc<RgbaImage>>,
    result: Option<Arc<RgbaImage>>,
    slider: Entity<ComparisonSlider>,
    service: Arc<Service>,
    processing: bool,
    saving: bool,
    /// An image decoding, and which pick it is (the latest wins).
    loading: bool,
    load_version: u64,
    guide_highlighted: bool,
    guide_since: Instant,
    model_combo_open: bool,
    device_combo_open: bool,
    notification: Option<Notification>,
    notification_version: u64,
    notification_hovered: bool,
    focus: FocusHandle,
}

impl BackgroundRemoverWindow {
    fn new(task: TaskSettings, models_folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = stored_options(&task, cx);
        let mut this = Self {
            task,
            models_folder,
            models: Vec::new(),
            selected_model: None,
            device: to_device(options.selected_device),
            image_path: None,
            source: None,
            result: None,
            slider: cx.new(|_| ComparisonSlider::new()),
            service: Arc::new(Service::new()),
            processing: false,
            saving: false,
            loading: false,
            load_version: 0,
            guide_highlighted: true,
            guide_since: Instant::now(),
            model_combo_open: false,
            device_combo_open: false,
            notification: None,
            notification_version: 0,
            notification_hovered: false,
            focus: sharex_ui::focus::initial_focus(window, cx),
        };
        this.refresh_models(cx);
        // The session is dropped on its own thread: dropped here it held the closing window for about 350 ms. A run in
        // progress finishes first.
        cx.on_release(|this: &mut Self, _| {
            let service = this.service.clone();
            let _ = std::thread::Builder::new().name("bg-remover-unload".into()).spawn(move || service.unload());
        })
        .detach();
        this
    }

    /// `RefreshModels`.
    fn refresh_models(&mut self, cx: &mut Context<Self>) {
        let remembered = self.selected_model.and_then(|i| self.models.get(i)).map(|m| m.file_name.clone()).unwrap_or_else(|| stored_options(&self.task, cx).selected_model_file_name);
        self.models = Model::list(&self.models_folder).unwrap_or_else(|e| {
            log::warn!("scanning the background removal models failed: {e:#}");
            Vec::new()
        });
        self.selected_model = pick_model(&self.models, &remembered);
        self.guide_highlighted = self.models.is_empty();
        self.guide_since = Instant::now();
        self.remember_model(cx);
        cx.notify();
    }

    /// `OnSelectedModelChanged`.
    fn remember_model(&self, cx: &mut App) {
        if let Some(name) = self.selected_model.and_then(|i| self.models.get(i)).map(|m| m.file_name.clone()) {
            update_options(&self.task, cx, |o| o.selected_model_file_name = name);
        }
    }

    /// `OpenModelsFolder`: created first, then shown, and the list read again.
    fn open_models_folder(&mut self, cx: &mut Context<Self>) {
        if !AppState::get(cx).paths.sandbox
            && let Err(e) = std::fs::create_dir_all(&self.models_folder)
        {
            log::warn!("creating the models folder failed: {e:#}");
            return;
        }
        if self.models_folder.is_dir() {
            sharex_core::shell::open_path(&self.models_folder);
        }
        self.refresh_models(cx);
    }

    /// `BrowseImageAsync`.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.processing {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(t::BackgroundRemoverViewModel_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.load_image(path, cx));
            }
        })
        .detach();
    }

    /// `LoadImage`: a file that doesn't decode is left out.
    /// The decode runs off the UI thread; C# decodes at once, so the last pick wins and Remove waits for it.
    fn load_image(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.processing {
            return;
        }
        self.load_version += 1;
        let version = self.load_version;
        self.loading = true;
        cx.notify();
        let work = sharex_ui::large_stack::spawn_fallible("bg-remover-load", {
            let path = path.clone();
            move || sharex_imaging::load_image(&path)
        });
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.load_version != version {
                    return;
                }
                this.loading = false;
                match loaded {
                    Ok(image) => this.set_source(image, path, cx),
                    Err(e) => {
                        log::warn!("loading {} failed: {e:#}", path.display());
                        this.show_error(ie::EditorView_FailedToLoadImageFileFormat, &e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn shown(image: &Arc<RgbaImage>) -> SliderImage {
        (sharex_ui::to_render_image((**image).clone()), image.dimensions())
    }

    /// `SetSourceImage`: the result goes.
    fn set_source(&mut self, image: RgbaImage, path: PathBuf, cx: &mut Context<Self>) {
        let image = Arc::new(image);
        let left = Self::shown(&image);
        self.source = Some(image);
        self.result = None;
        self.image_path = Some(path);
        self.slider.update(cx, |s, cx| s.set_images(Some(left), None, cx));
        cx.notify();
    }

    /// `CanRemoveBackground`.
    fn can_remove(&self) -> bool {
        self.image_path.is_some() && self.selected_model.is_some() && !self.processing && !self.loading
    }

    /// `RemoveBackgroundAsync`: the image is read from its file again, as C# decodes `ImagePath`.
    fn remove_background(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(model)) = (self.image_path.clone(), self.selected_model.and_then(|i| self.models.get(i)).cloned()) else { return };
        if self.processing || self.loading {
            return;
        }
        self.processing = true;
        // `SetSourceImage` runs before the model in C#, so the previous result is gone, also when this run fails.
        self.result = None;
        self.slider.update(cx, |s, cx| s.set_right(None, cx));
        cx.notify();
        let device = self.device;
        let service = self.service.clone();
        let started = Instant::now();
        let work = sharex_ui::large_stack::spawn_fallible("bg-remover-run", move || {
            let image = sharex_imaging::load_image(&path)?;
            let removal = service.remove_background(&image, &model, device)?;
            Ok::<_, anyhow::Error>((image, path, removal, model))
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.processing = false;
                match outcome {
                    Ok((image, path, removal, model)) => {
                        this.set_source(image, path, cx);
                        let result = Arc::new(removal.image);
                        let right = Self::shown(&result);
                        this.result = Some(result);
                        this.slider.update(cx, |s, cx| {
                            s.set_right(Some(right), cx);
                            s.set_position(0.0, cx);
                        });
                        let elapsed = started.elapsed().as_millis();
                        this.show_notification(tr(t::BackgroundRemoverViewModel_Background_removed_ms).replace("{0}", &elapsed.to_string()), i::ERASER, cx);
                        log::debug!(
                            "Background removal (device={}, execution={}, model={}, {}): total={elapsed} ms, session={} ms, preprocess={} ms, inference={} ms, postprocess={} ms",
                            device.name(),
                            removal.execution_device,
                            model.file_name,
                            if removal.session_cached { "cached" } else { "not cached" },
                            removal.session_setup_ms,
                            removal.preprocessing_ms,
                            removal.inference_ms,
                            removal.postprocessing_ms
                        );
                    }
                    Err(e) => {
                        log::warn!("Background removal failed: {e:#}");
                        this.show_error(t::BackgroundRemoverViewModel_Removal_failed, &e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `CanSaveImage`.
    fn can_save(&self) -> bool {
        self.result.is_some() && !self.processing && !self.saving
    }

    /// `SaveAsync`: over a PNG or WebP source, else as `SaveAsAsync`.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        if saves_over_source(self.image_path.as_deref()) {
            let path = self.image_path.clone().expect("checked by saves_over_source");
            self.write(path, i::SAVE, cx);
        } else {
            self.save_as_with(i::SAVE, window, cx);
        }
    }

    fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_save() {
            self.save_as_with(i::SAVE_AS, window, cx);
        }
    }

    /// `SaveImageAsAsync`.
    fn save_as_with(&mut self, icon: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.image_path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| AppState::get(cx).screenshots_folder());
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&suggested_name(self.image_path.as_deref())), &save_types(), cx);
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut chosen = receiver.await.ok().and_then(|r| r.ok()).flatten();
            // A name typed without an extension gets `.png` (`DefaultExtension`). Where the dialog doesn't add it
            // itself (GPUI's prompt, without types) and that file exists, the dialog opens again on it, so the system
            // asks before replacing it, as the C# picker does.
            if let Some(path) = chosen.clone().filter(|p| p.extension().is_none())
                && path.with_extension("png").exists()
            {
                let png = path.with_extension("png");
                let dir = png.parent().map(Path::to_path_buf).unwrap_or_default();
                let name = file_name(&png);
                let again = this.update(cx, |_, cx| sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &save_types(), cx));
                chosen = match again {
                    Ok(receiver) => receiver.await.ok().and_then(|r| r.ok()).flatten(),
                    Err(_) => None,
                };
            }
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if let Some(path) = chosen {
                    this.write(path, icon, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn write(&mut self, path: PathBuf, icon: &'static str, cx: &mut Context<Self>) {
        let Some(image) = self.result.clone() else { return };
        self.saving = true;
        cx.notify();
        let work = sharex_ui::large_stack::spawn_fallible("bg-remover-save", move || save_result(&image, &path));
        cx.spawn(async move |this, cx| {
            let saved = work.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match saved {
                    Ok(path) => this.show_notification(tr(t::BackgroundRemoverViewModel_Image_saved_file_path).replace("{0}", &path.display().to_string()), icon, cx),
                    Err(e) => {
                        log::warn!("saving the background removal result failed: {e:#}");
                        this.show_error(ie::EditorView_FailedToSaveImageFileFormat, &e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Says what failed (`key`, with the reason in its `{0}`) in the notification, which stays longer than a success.
    fn show_error(&mut self, key: sharex_l10n::Key, error: &anyhow::Error, cx: &mut Context<Self>) {
        self.show_notification_for(tr(key).replace("{0}", &error.to_string()), i::WARNING, ERROR_DURATION, cx);
    }

    /// `ShowNotificationAsync`: 2.4 s, longer while the pointer is over it; a newer one replaces it.
    fn show_notification(&mut self, text: String, icon: &'static str, cx: &mut Context<Self>) {
        self.show_notification_for(text, icon, NOTIFICATION_DURATION, cx);
    }

    fn show_notification_for(&mut self, text: String, icon: &'static str, duration: Duration, cx: &mut Context<Self>) {
        self.notification_version += 1;
        let version = self.notification_version;
        self.notification = Some(Notification { text, icon, version });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            loop {
                let hovered = this.update(cx, |this, _| this.notification_version == version && this.notification_hovered).unwrap_or(false);
                if !hovered {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.notification.as_ref().is_some_and(|n| n.version == version) {
                    this.notification = None;
                    this.notification_hovered = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn model_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = self.models.iter().map(|m| SharedString::from(m.display_name())).collect();
        let enabled = !self.processing;
        let open = self.model_combo_open;
        let select = std::rc::Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.model_combo_open = false;
            if index < this.models.len() {
                this.selected_model = Some(index);
                this.remember_model(cx);
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.model_combo_open = open;
            cx.notify();
        });
        let nav = combo::state("bg-model", window, cx);
        let keys = ComboKeys::new(open, names.clone(), self.selected_model, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        let text = self.selected_model.and_then(|i| names.get(i).cloned());
        let trigger = sharex_ui::a11y::name(fields::combo("bg-model", text, "", enabled, p), tr(t::BackgroundRemoverWindow_Background_removal_model))
            .font_weight(FontWeight::SEMIBOLD)
            .tip_if_enabled(enabled, tr(t::BackgroundRemoverWindow_Background_removal_model))
            .when(enabled, |d| {
                d.on_click(cx.listener(|this, e, _, cx| {
                    if sharex_ui::dismiss::just_closed("bg-model", e) {
                        return;
                    }
                    this.model_combo_open = !this.model_combo_open;
                    cx.notify();
                }))
            });
        let mut el = div().relative().flex_1().min_w_0().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1());
        if open && !names.is_empty() {
            let list = form::combo_list("bg-model-list", names, self.selected_model.unwrap_or(usize::MAX), 200.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    fn device_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = Device::ALL.iter().map(|d| SharedString::from(device_name(*d))).collect();
        let selected = Device::ALL.iter().position(|d| *d == self.device);
        let enabled = !self.processing;
        let open = self.device_combo_open;
        let select = std::rc::Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.device_combo_open = false;
            if let Some(d) = Device::ALL.get(index) {
                this.device = *d;
                let device = from_device(*d);
                update_options(&this.task, cx, |o| o.selected_device = device);
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.device_combo_open = open;
            cx.notify();
        });
        let nav = combo::state("bg-device", window, cx);
        let keys = ComboKeys::new(open, names.clone(), selected, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        let trigger = sharex_ui::a11y::name(fields::combo("bg-device", selected.and_then(|i| names.get(i).cloned()), "", enabled, p), tr(t::BackgroundRemoverWindow_Processing_device))
            .font_weight(FontWeight::SEMIBOLD)
            .min_w(px(88.0))
            .tip_if_enabled(enabled, tr(t::BackgroundRemoverWindow_Processing_device))
            .when(enabled, |d| {
                d.on_click(cx.listener(|this, e, _, cx| {
                    if sharex_ui::dismiss::just_closed("bg-device", e) {
                        return;
                    }
                    this.device_combo_open = !this.device_combo_open;
                    cx.notify();
                }))
            });
        let mut el = div().relative().flex_none().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if open {
            let list = form::combo_list("bg-device-list", names, selected.unwrap_or(0), 88.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }
}

/// A square button holding a 17px icon (`model-action-icon`), as wide as it is tall, with a tooltip.
fn square_button(id: &'static str, key: &'static str, tip: &'static str, enabled: bool, highlight: Option<f32>, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let frame = match highlight {
        // `Button.guide-highlight`: the accent fill and border, the accent foreground, pulsing between 40% and full.
        Some(opacity) => button_frame(id, p, true, !enabled).bg(sharex_ui::accent_gradient(p)).border_color(hsla(p.accent_border)).opacity(opacity),
        None => button_frame(id, p, false, !enabled),
    };
    sharex_ui::a11y::name(frame, tip)
        .w(px(40.0))
        .h(px(40.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(button_icon(key, 17.0, highlight.is_some(), enabled, p))
        .button_tip_if_enabled(enabled, tip)
}

/// A button with a string, as `Button Content="..."`.
fn text_button(id: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::Text, enabled, p), label).child(label)
}

/// A button with an icon and a `TextBlock`, 8 apart.
fn icon_text_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::TextBlock, enabled, p), label)
        .gap(px(8.0))
        .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
        // Measured on the reference: the icon fills 14px and the label is 12px.
        .child(button_icon(key, 14.0, false, enabled, p))
        .child(div().text_size(px(12.0)).child(sharex_ui::rounded_text::rounded_text(label)))
}

/// The guide button's pulse: 1.2 s from 40% to full and back.
fn pulse(elapsed: f32) -> f32 {
    let t = (elapsed / 1.2).fract();
    let k = if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
    0.4 + 0.6 * k
}

impl Render for BackgroundRemoverWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let shadow_scale = window.scale_factor();
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.processing;
        let highlight = self.guide_highlighted.then(|| {
            window.request_animation_frame();
            pulse(self.guide_since.elapsed().as_secs_f32())
        });
        let path_text = self.image_path.as_ref().map_or_else(|| tr(t::ImageComparerWindow_No_image_selected).to_owned(), |p| p.display().to_string());
        let label = |text: &'static str| div().flex_none().child(text);
        let image_row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(label(tr(t::BackgroundRemoverWindow_Image)))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(path_text))
            .child(text_button("bg-browse", tr(t::BackgroundRemoverWindow_Browse), idle, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse(w, cx)))));
        let models = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(self.model_combo(&p, window, cx))
            .child(square_button("bg-refresh", i::REFRESH, tr(t::BackgroundRemoverWindow_Refresh_models), idle, None, &p).when(idle, |d| d.on_click(cx.listener(|this, _, _, cx| this.refresh_models(cx)))))
            .child(square_button("bg-open-folder", i::FOLDER_OPEN, tr(t::BackgroundRemoverWindow_Open_models_folder), idle, None, &p).when(idle, |d| d.on_click(cx.listener(|this, _, _, cx| this.open_models_folder(cx)))))
            .child(square_button("bg-guide", i::HELP, tr(t::BackgroundRemoverWindow_Open_guide_page), true, highlight, &p).on_click(|_, _, _| sharex_core::shell::open_url(GUIDE_URL)))
            .child(div().mx(px(8.0)).flex_none().child(tr(t::BackgroundRemoverWindow_Device)))
            .child(self.device_combo(&p, window, cx));
        let can_remove = self.can_remove();
        let model_row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(label(tr(t::BackgroundRemoverWindow_Models)))
            .child(models)
            .child(text_button("bg-remove", tr(t::BackgroundRemoverWindow_Remove_Background), can_remove, &p).when(can_remove, |d| d.on_click(cx.listener(|this, _, _, cx| this.remove_background(cx)))));
        let preview = panel(&p).flex_1().min_h_0().relative().overflow_hidden().map(|d| {
            if self.image_path.is_some() {
                d.child(div().absolute().inset(px(12.0)).child(self.slider.clone()))
            } else {
                d.flex().items_center().justify_center().child(div().text_size(px(16.0)).font_weight(FontWeight::NORMAL).child(tr(t::BackgroundRemoverWindow_Select_an_image_to_preview_it_here)))
            }
        });
        let can_save = self.can_save();
        let actions = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(icon_text_button("bg-save", i::SAVE, tr(t::BackgroundRemoverWindow_Save), can_save, &p).when(can_save, |d| d.on_click(cx.listener(|this, _, w, cx| this.save(w, cx)))))
            .child(icon_text_button("bg-save-as", i::SAVE_AS, tr(t::BackgroundRemoverWindow_Save_as), can_save, &p).when(can_save, |d| d.on_click(cx.listener(|this, _, w, cx| this.save_as(w, cx)))));
        let toast = self.notification.as_ref().map(|n| {
            // `Border.app-toast`: `Background.Popup`, 1px border, radius 8, padding 14,10, an 18px accent icon 10px from
            // the text; 68px above the bottom.
            div().absolute().bottom(px(68.0)).left(px(16.0)).right(px(16.0)).flex().justify_center().child(
                div()
                    .id("bg-notification")
                    .max_w(px(640.0))
                    .cursor(CursorStyle::PointingHand)
                    .bg(hsla(p.background_popup))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(8.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .shadow(vec![sharex_ui::shadow::from_avalonia(shadow_scale, 0.0, 14.0, 28.0, -16.0, Rgba8::argb(0x70000000))])
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .on_hover(cx.listener(|this, hovered: &bool, _, _| this.notification_hovered = *hovered))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.notification = None;
                            this.notification_hovered = false;
                            cx.notify();
                        }),
                    )
                    .child(icon(n.icon, 18.0, p.accent_icon))
                    .child(div().text_color(hsla(p.text)).child(sharex_ui::line_text::wrapping(n.text.clone()))),
            )
        });
        div()
            .id("background-remover")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .when(self.processing, |d| d.cursor(CursorStyle::Arrow))
            // `DragDrop`: the first dropped file, while idle.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(file) = paths.paths().iter().find(|p| p.is_file()).cloned() {
                    this.load_image(file, cx);
                }
            }))
            .child(
                div()
                    .size_full()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(panel(&p).p(px(12.0)).flex().flex_col().gap(px(8.0)).child(image_row).child(model_row))
                    .child(preview)
                    .child(actions),
            )
            .children(toast)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Model {
        Model { path: PathBuf::from(name), file_name: name.to_owned(), file_size: 1 }
    }

    #[test]
    fn the_remembered_model_is_picked_again() {
        let models = [model("a.onnx"), model("U2Net.onnx")];
        assert_eq!(pick_model(&models, "u2net.ONNX"), Some(1));
        assert_eq!(pick_model(&models, "gone.onnx"), Some(0));
        assert_eq!(pick_model(&[], "a.onnx"), None);
    }

    #[test]
    fn save_overwrites_png_and_webp_and_save_as_suggests_output() {
        assert!(saves_over_source(Some(Path::new("C:/x/shot.PNG"))));
        assert!(saves_over_source(Some(Path::new("/x/shot.webp"))));
        assert!(!saves_over_source(Some(Path::new("/x/photo.jpg"))));
        assert!(!saves_over_source(None));
        assert_eq!(suggested_name(Some(Path::new("/x/photo.jpg"))), "photo-output.png");
        assert_eq!(suggested_name(None), "image-output.png");
    }

    #[test]
    fn results_are_png_unless_the_name_says_webp() {
        let dir = sharex_test_support::temp_dir("bg-save");
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 128]));
        let png = save_result(&image, &dir.join("out")).unwrap();
        assert_eq!(png, dir.join("out.png"));
        assert_eq!(image::ImageFormat::from_path(&png).unwrap(), image::ImageFormat::Png);
        let named_jpg = save_result(&image, &dir.join("out.jpg")).unwrap();
        assert_eq!(image::guess_format(&std::fs::read(&named_jpg).unwrap()).unwrap(), image::ImageFormat::Png);
        let webp = save_result(&image, &dir.join("out.webp")).unwrap();
        assert_eq!(image::guess_format(&std::fs::read(&webp).unwrap()).unwrap(), image::ImageFormat::WebP);
    }

    #[test]
    fn the_guide_pulses_between_40_percent_and_full() {
        assert!((pulse(0.0) - 0.4).abs() < 1e-5);
        assert!((pulse(0.6) - 1.0).abs() < 1e-5);
        assert!((pulse(1.2 - 1e-4) - 0.4).abs() < 1e-3);
    }
}
