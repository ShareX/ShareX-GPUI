//! The Analyze image window (`ShareX.Tools/Tools/AnalyzeImage/AnalyzeImageWindow.axaml`, `AnalyzeImageViewModel`,
//! `TaskHelpers.AnalyzeImage`): an image from a region, a file or a drop, a prompt, and the answer of the AI provider
//! set up in the options (`analyze_image_options.rs`). The requests and answers are `sharex_tools::analyze_image`,
//! sent off the UI thread through `sharex-uploaders`' HTTP client.

use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::state::AppState;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::{
    div, point, prelude::FluentBuilder, px, relative, size, Animation, AnimationExt, App, AppContext, Bounds, ClickEvent, Context, Corners, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, RenderImage,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use image::RgbaImage;
use sharex_core::settings::{AIOptions, AIProvider, TaskSettings};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::analyze_image as ai;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_frame, button_icon, button_text, ButtonContent};
use sharex_ui::{fields, form, hsla, icon, Theme};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use sharex_ui::text_undo::SetText as _;

const PRESET_POPUP: &str = "analyze-image-preset";

/// Initial content loaded into [`AnalyzeImageWindow`] when it opens.
enum InitialInput {
    None,
    File(PathBuf),
    Image(RgbaImage),
}

/// `TaskHelpers.AnalyzeImage(taskSettings)`: the window without an image.
pub fn open(task: &TaskSettings, cx: &mut App) {
    show(None, task, cx);
}

/// `TaskHelpers.AnalyzeImage(filePath, taskSettings)`: the window with `file`, or without an image.
pub fn show(file: Option<PathBuf>, task: &TaskSettings, cx: &mut App) {
    let initial = match file {
        Some(path) => InitialInput::File(path),
        None => InitialInput::None,
    };
    open_with(initial, task, cx);
}

/// Opens the Analyze image window directly from an in-memory capture (used in `-sandbox` mode or when no file was
/// written to disk).
pub(crate) fn show_image(image: RgbaImage, task: &TaskSettings, cx: &mut App) {
    open_with(InitialInput::Image(image), task, cx);
}

fn open_with(initial: InitialInput, task: &TaskSettings, cx: &mut App) {
    // Width 1000, Height 650, MinWidth 820, MinHeight 560, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1000.0), px(650.0)), cx);
    let title = SharedString::from(tr(t::AnalyzeImageWindow_ShareX_Analyze_image));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(820.0), px(560.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let task = task.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| AnalyzeImageWindow::new(initial, task, window, cx))
    });
    sharex_ui::open_detached(opened, "Analyze image window", cx);
}

/// `ToolsSettingsReference.AIOptions`: the options as they are now where the task keeps them, the hotkey's own tools
/// settings or the default task settings. C# shares one object between every window that uses them, so each reads
/// them here instead of keeping a copy.
pub(crate) fn stored_options(task: &TaskSettings, cx: &App) -> AIOptions {
    AppState::get(cx).tools_owner(task).tools().ai_options
}

/// Changes the options where the task keeps them (see [`stored_options`]), only what `change` touches.
pub(crate) fn update_options(task: &TaskSettings, cx: &mut App, change: impl FnOnce(&mut AIOptions)) {
    let settings = AppState::get_mut(cx).tools_owner_mut(task);
    change(&mut settings.tools_settings.get_or_insert_with(Default::default).ai_options);
}

/// `AIOptions` as the requests take them.
pub(crate) fn request_settings(o: &AIOptions) -> ai::Settings {
    ai::Settings {
        provider: Some(provider(o.provider)),
        openai_api_key: o.openai_api_key.clone(),
        openai_model: o.openai_model.clone(),
        openai_custom_url: o.openai_custom_url.clone(),
        openai_reasoning_effort: o.openai_reasoning_effort.clone(),
        openai_verbosity: o.openai_verbosity.clone(),
        gemini_api_key: o.gemini_api_key.clone(),
        gemini_model: o.gemini_model.clone(),
        openrouter_api_key: o.openrouter_api_key.clone(),
        openrouter_model: o.openrouter_model.clone(),
    }
}

pub(crate) fn provider(p: AIProvider) -> ai::Provider {
    match p {
        AIProvider::OpenAI => ai::Provider::OpenAI,
        AIProvider::Gemini => ai::Provider::Gemini,
        AIProvider::OpenRouter => ai::Provider::OpenRouter,
        AIProvider::OpenAILegacy => ai::Provider::OpenAILegacy,
    }
}

/// Sends `request` and hands back the response, or the error of a request that got none.
pub(crate) fn send(request: &ai::Request, proxy: Option<sharex_uploaders::http::ProxySettings>) -> anyhow::Result<sharex_uploaders::http::ResponseInfo> {
    use sharex_uploaders::http::{Body, Method};
    let job = sharex_uploaders::Job { proxy, ..Default::default() };
    // `HttpClient.Timeout`'s default: a server that never answers ends in an error after 100 seconds.
    let timeout = Some(Duration::from_secs(100));
    match &request.body {
        Some(json) => {
            let body = Body::Bytes(json.clone().into_bytes(), Some("application/json; charset=utf-8".into()));
            sharex_uploaders::http::send_with_timeout(&job, Method::Post, &request.url, &request.headers, body, timeout)
        }
        None => sharex_uploaders::http::send_with_timeout(&job, Method::Get, &request.url, &request.headers, Body::None, timeout),
    }
}

/// `{0:N0}`: whole numbers with the region's thousands separator.
fn thousands(n: u128) -> String {
    sharex_core::locale::number(n.min(i64::MAX as u128) as i64)
}

/// `AnalyzeImageViewModel.PresetPrompts`.
fn presets() -> [&'static str; 4] {
    [
        tr(t::AnalyzeImageViewModel_What_is_in_this_image),
        tr(t::AnalyzeImageViewModel_Thoroughly_describe_this_image),
        tr(t::AnalyzeImageViewModel_Transcribe_image_text),
        tr(t::AnalyzeImageViewModel_Translate_text_into_English),
    ]
}

/// The loaded image: from a file (`_imagePath`) or a captured region (`_imageData`).
struct Loaded {
    path: Option<PathBuf>,
    image: Arc<RgbaImage>,
    render: Arc<RenderImage>,
}

pub struct AnalyzeImageWindow {
    task: TaskSettings,
    options: AIOptions,
    image: Option<Loaded>,
    /// Previews replaced since the last render, freed from the sprite atlas at the next one.
    stale: Vec<Arc<RenderImage>>,
    prompt: Entity<TextareaState>,
    result: Entity<TextareaState>,
    /// `ResultText`, its line endings CR LF.
    result_text: String,
    preset: Option<usize>,
    preset_open: bool,
    busy: bool,
    /// Whether a file is being read.
    loading: bool,
    elapsed: String,
    error: String,
    /// The options dialog, while it is open (`ShowDialog`).
    options_open: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl AnalyzeImageWindow {
    fn new(initial: InitialInput, task: TaskSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = stored_options(&task, cx);
        let prompt = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).default_value(options.input.clone())));
        let result = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx)));
        let subs = vec![
            // `OnPromptChanged`: the prompt is the options' `Input`.
            cx.subscribe(&prompt, |this: &mut Self, state, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    let input = state.read(cx).value().to_string();
                    this.options.input = input.clone();
                    update_options(&this.task, cx, |o| o.input = input);
                }
            }),
        ];
        let mut this = Self {
            task,
            options,
            image: None,
            stale: Vec::new(),
            prompt,
            result,
            result_text: String::new(),
            preset: None,
            preset_open: false,
            busy: false,
            loading: false,
            elapsed: String::new(),
            error: String::new(),
            options_open: false,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        // `OnOpened` → `InitializeAsync`, once the window is up and its file is read.
        match initial {
            InitialInput::File(path) => this.load_file(path, |this, _, window, cx| this.initialize(window, cx), window, cx),
            InitialInput::None => cx.defer_in(window, |this, window, cx| this.initialize(window, cx)),
            InitialInput::Image(image) => {
                this.set_image(None, image, cx);
                cx.defer_in(window, |this, window, cx| this.initialize(window, cx));
            }
        }
        this
    }

    /// `InitializeAsync`: a region when there is no image (`AutoStartRegion`), then the analysis (`AutoStartAnalyze`).
    fn initialize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.image.is_none() && self.options.auto_start_region {
            let analyze = self.options.auto_start_analyze;
            self.capture_region(analyze, window, cx);
        } else if self.image.is_some() && self.options.auto_start_analyze {
            self.analyze(window, cx);
        }
    }

    fn has_result(&self) -> bool {
        !self.result_text.trim().is_empty()
    }

    fn has_key(&self) -> bool {
        request_settings(&self.options).has_api_key()
    }

    /// `CanAnalyze`.
    fn can_analyze(&self) -> bool {
        self.image.is_some() && self.has_key() && self.idle()
    }

    /// `IsIdle`; the window also waits for its options dialog, which only Windows can make modal.
    fn idle(&self) -> bool {
        !self.busy && !self.loading && !self.options_open
    }

    /// `ImageDescription`: the file's name, or "Captured region".
    fn description(&self) -> String {
        match self.image.as_ref().and_then(|l| l.path.as_ref()) {
            Some(path) => file_name(path),
            None => tr(t::AnalyzeImageViewModel_Captured_region).to_string(),
        }
    }

    fn set_image(&mut self, path: Option<PathBuf>, image: RgbaImage, cx: &mut Context<Self>) {
        let render = crate::image_preview::preview_texture(&image);
        self.set_loaded(Loaded { path, image: Arc::new(image), render }, cx);
    }

    fn set_loaded(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        if let Some(old) = self.image.replace(loaded) {
            self.stale.push(old.render);
        }
        self.error.clear();
        cx.notify();
    }

    /// `LoadImage(filePath)`: the preview, or the error of a file that isn't an image. It is read off the UI thread, as
    /// a large image takes a while; `then` runs after it, with whether there is an image.
    fn load_file(&mut self, path: PathBuf, then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let work = sharex_ui::large_stack::spawn_fallible("analyze-image-load", move || {
            let image = sharex_imaging::load_image(&path)?;
            let render = crate::image_preview::preview_texture(&image);
            anyhow::Ok(Loaded { path: Some(path), image: Arc::new(image), render })
        });
        cx.spawn_in(window, async move |this, cx| {
            let loaded = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                let ok = loaded.is_ok();
                match loaded {
                    Ok(loaded) => this.set_loaded(loaded, cx),
                    Err(e) => this.error = e.to_string(),
                }
                then(this, ok, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `CaptureRegionAsync`: the window is minimized for the capture (`Task.Delay(250)`), then restored and
    /// activated.
    fn capture_region(&mut self, analyze_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        window.minimize_window();
        let handle = window.window_handle();
        let task = self.task.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            cx.update(|cx| {
                let done = move |image: Option<RgbaImage>, cx: &mut App| {
                    let _ = handle.update(cx, |_, window, cx| {
                        crate::platform::show_window(window, cx);
                        window.activate_window();
                        let _ = this.update(cx, |this, cx| {
                            if let Some(image) = image {
                                this.set_image(None, image, cx);
                                if analyze_after {
                                    this.analyze(window, cx);
                                }
                            }
                        });
                    });
                };
                crate::jobs::capture_region_image(&task, Box::new(done), cx);
            });
        })
        .detach();
    }

    /// `SelectImageAsync`: the picked file, analyzed.
    fn select_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(t::AnalyzeImageWindow_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    // Nothing changes under an analysis that started while the picker was open.
                    if this.idle() {
                        let analyze = |this: &mut Self, ok: bool, window: &mut Window, cx: &mut Context<Self>| {
                            if ok {
                                this.analyze(window, cx);
                            }
                        };
                        this.load_file(path, analyze, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn set_result(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let shown = text.replace("\r\n", "\n");
        self.result_text = text;
        self.result.set_text(shown, window, cx);
    }

    /// `AnalyzeAsync`.
    fn analyze(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.options = stored_options(&self.task, cx);
        if !self.can_analyze() {
            if self.image.is_some() && !self.has_key() {
                self.error = tr(t::AnalyzeImageViewModel_Configure_API_key).to_string();
                cx.notify();
            }
            return;
        }
        let Some((path, image)) = self.image.as_ref().map(|l| (l.path.clone(), l.image.clone())) else { return };
        self.busy = true;
        self.set_result(tr(t::AnalyzeImageViewModel_Thinking).to_string(), window, cx);
        self.elapsed.clear();
        self.error.clear();
        cx.notify();
        let settings = request_settings(&self.options);
        let provider = provider(self.options.provider);
        let prompt = self.options.input.clone();
        let default_prompt = tr(t::AnalyzeImageViewModel_What_is_in_this_image).to_string();
        let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
        let started = Instant::now();
        let work = sharex_ui::large_stack::spawn_fallible("analyze-image", move || {
            let source = match &path {
                Some(p) => ai::Source::File(p),
                None => ai::Source::Image(&image),
            };
            let encoded = ai::encoded_image(provider, &source).map_err(|e| e.to_string())?;
            let request = ai::analyze_request(provider, &settings, &prompt, &default_prompt, &encoded);
            let response = send(&request, proxy).map_err(|e| sharex_uploaders::http::error_chain(&e))?;
            ai::parse_answer(provider, response.status, &response.status_text, &response.text).map_err(|e| match e {
                ai::AnswerError::Api(ai::Provider::Gemini, body) => tr(t::GeminiProvider_API_error).replace("{0}", &body),
                ai::AnswerError::Api(_, body) => tr(t::OpenRouterProvider_API_error).replace("{0}", &body),
                ai::AnswerError::Invalid => tr(t::AnalyzeImageWindow_Response_unreadable).to_string(),
                e => e.to_string(),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match answer {
                    Ok(text) => {
                        this.set_result(ai::crlf(&text), window, cx);
                        this.elapsed = tr(t::AnalyzeImageViewModel_Time_ms).replace("{0:N0}", &thousands(started.elapsed().as_millis()));
                        if this.options.auto_copy_result && this.has_result() {
                            this.copy_result_text();
                        }
                        if this.has_result() {
                            crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &this.task);
                        }
                    }
                    Err(e) => {
                        log::warn!("image analysis failed: {e}");
                        this.set_result(String::new(), window, cx);
                        this.error = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `CopyResultAsync`: copies the result and plays the ActionCompleted sound.
    fn copy_result(&self) {
        if self.has_result() {
            self.copy_result_text();
            crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &self.task);
        }
    }

    /// `CopyTextRequested(ResultText)`, which the automatic copy after an analysis does without a sound of its own.
    fn copy_result_text(&self) {
        if let Err(e) = sharex_core::clipboard::copy_text(&self.result_text) {
            log::error!("copying the analysis failed: {e:#}");
        }
    }

    /// `EditOptionsAsync`: the options dialog over this window, which takes no input while it is open.
    fn edit_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        let this = cx.entity().downgrade();
        let task = self.task.clone();
        let opened = crate::analyze_image_options::show(
            stored_options(&self.task, cx),
            window,
            move |saved, cx| {
                // `Save`: everything but `Input`, which stays as it is now.
                if let Some(saved) = saved {
                    update_options(&task, cx, |o| {
                        let input = std::mem::take(&mut o.input);
                        *o = saved;
                        o.input = input;
                    });
                }
                let _ = this.update(cx, |this, cx| {
                    this.options_open = false;
                    this.options = stored_options(&this.task, cx);
                    cx.notify();
                });
            },
            cx,
        );
        self.options_open = opened;
    }

    fn select_preset(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.preset_open = false;
        if let Some(text) = presets().get(index) {
            self.preset = Some(index);
            // `OnSelectedPresetChanged`: the preset becomes the prompt.
            self.prompt.set_text(text.to_string(), window, cx);
            self.options.input = text.to_string();
            update_options(&self.task, cx, |o| o.input = text.to_string());
        }
        cx.notify();
    }

    fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        if let Some(path) = paths.paths().first().filter(|p| p.is_file()).cloned() {
            self.load_file(path, |_, _, _, _| {}, window, cx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn action_button(&self, id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette, f: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>) -> impl IntoElement {
        // A `Button` holding an icon and a `TextBlock`.
        sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
            .h(px(40.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
            .child(button_icon(key, 14.0, false, enabled, p))
            .child(label)
            .when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))))
    }

    fn preset_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<SharedString> = presets().iter().map(|s| SharedString::from(*s)).collect();
        let text = self.preset.and_then(|i| names.get(i).cloned());
        let trigger = sharex_ui::a11y::name(auto_combo("analyze-image-preset", text, tr(t::AnalyzeImageWindow_Choose_a_preset_prompt), p, window, cx), tr(t::AnalyzeImageWindow_Prompt))
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                if !this.preset_open && sharex_ui::dismiss::just_closed(PRESET_POPUP, e) {
                    return;
                }
                this.preset_open = !this.preset_open;
                cx.notify();
            }));
        let select = std::rc::Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, window, cx| this.select_preset(index, window, cx)));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.preset_open = open;
            cx.notify();
        });
        let keys = ComboKeys::new(self.preset_open, names.clone(), self.preset, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (trigger, list_keys) = combo::attach(PRESET_POPUP, trigger, keys, p, window, cx);
        let mut el = div().relative().flex().child(trigger);
        if self.preset_open {
            let list = form::combo_list("analyze-image-preset-list", names, self.preset.unwrap_or(usize::MAX), 120.0, list_keys, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    fn preview(&self, p: &Palette) -> impl IntoElement {
        let body = match &self.image {
            Some(loaded) => {
                let image = loaded.render.clone();
                let (iw, ih) = loaded.image.dimensions();
                // `Image Stretch="Uniform" Margin="8"`.
                div()
                    .size_full()
                    .p(px(8.0))
                    .child(
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds: Bounds<Pixels>, _, window, _| {
                                let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                let scale = (bw / iw as f32).min(bh / ih as f32);
                                let (w, h) = (iw as f32 * scale, ih as f32 * scale);
                                let r = Bounds::new(point(bounds.origin.x + px((bw - w) / 2.0), bounds.origin.y + px((bh - h) / 2.0)), size(px(w), px(h)));
                                let _ = window.paint_image(r, r, Corners::default(), image, 0, false);
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element()
            }
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(icon(i::IMAGE_UPLOAD, 42.0, p.text_secondary))
                .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(t::AnalyzeImageWindow_Select_or_drop_an_image)))
                .into_any_element(),
        };
        div()
            .id("analyze-image-preview")
            .flex_1()
            .min_h_0()
            .mx(px(12.0))
            .mb(px(12.0))
            .bg(hsla(p.control_background))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            .child(body)
            // `OnPreviewPointerPressed`: the image in the image viewer.
            .when_some(self.image.as_ref().map(|l| l.image.clone()), |d, image| {
                let name = self.description();
                d.on_mouse_down(MouseButton::Left, move |_, _, cx| crate::image_viewer::show_image(image.clone(), Some(name.clone()), cx))
            })
    }
}

/// A `ComboBox` as wide as what it shows (`HorizontalAlignment` left): the selected item in SemiBold, or the
/// placeholder in #969696, and the chevron in a 30px column.
pub(crate) fn auto_combo(id: &'static str, text: Option<SharedString>, placeholder: &'static str, p: &Palette, window: &mut Window, cx: &App) -> gpui::Stateful<gpui::Div> {
    let shown = text.clone().unwrap_or_else(|| placeholder.into());
    let (weight, color) = if text.is_some() { (FontWeight::SEMIBOLD, p.text) } else { (FontWeight::NORMAL, Rgba8::rgb(0x969696)) };
    let width = text_width(&shown, weight, window, cx) + 48.0;
    let hover = hsla(p.control_background_hover);
    div()
        .id(id)
        .h(px(40.0))
        .w(px(width))
        .max_w_full()
        .flex_none()
        .pl(px(7.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.control_background))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .child(div().flex_1().min_w_0().truncate().font_weight(weight).text_color(hsla(color)).child(shown))
        .child(div().w(px(30.0)).flex_none().flex().justify_center().child(icon(i::CHEVRON_DOWN, 14.0, p.text)))
}

/// How wide `text` is in the theme's 13px font, rounded up.
fn text_width(text: &str, weight: FontWeight, window: &Window, cx: &App) -> f32 {
    sharex_ui::fields::text_width(text, Theme::get(cx).font_family, weight, 13.0, window)
}

/// `ProgressBar Height="4" IsIndeterminate="True"`.
fn busy_bar(p: &Palette) -> impl IntoElement {
    div().h(px(4.0)).flex_none().relative().overflow_hidden().child(
        div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
            "analyze-image-busy",
            Animation::new(Duration::from_millis(1500)).repeat(),
            |d, t| d.left(relative(-0.4 + 1.4 * t)),
        ),
    )
}

impl Render for AnalyzeImageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        // Options saved in another window count here too.
        self.options = stored_options(&self.task, cx);
        let idle = self.idle();
        let image_header = div()
            .mx(px(12.0))
            .mt(px(12.0))
            .mb(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(section_heading(tr(t::AnalyzeImageWindow_Image), &p).flex_none())
            .when(self.image.is_some(), |d| d.child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.description())));
        let image_buttons = div()
            .mx(px(12.0))
            .mb(px(12.0))
            .flex()
            .gap(px(8.0))
            .child(self.action_button("analyze-select-region", i::CROP, tr(t::AnalyzeImageWindow_Select_region), idle, &p, |this, w, cx| this.capture_region(true, w, cx), cx))
            .child(self.action_button("analyze-select-image", i::IMAGE, tr(t::AnalyzeImageWindow_Select_image), idle, &p, |this, w, cx| this.select_image(w, cx), cx));
        let image_panel = tool_panel(&p).p_0().flex_1().min_h_0().overflow_hidden().flex().flex_col().child(image_header).child(image_buttons).child(self.preview(&p));
        let prompt_box = fields::text_box_for(&gpui::Focusable::focus_handle(&self.prompt, cx), true, &p)
            .h(px(110.0))
            .flex_none()
            .items_start()
            .pl(px(0.0))
            .pt(px(0.0))
            .pb(px(4.0))
            .child(div().size_full().relative().top(px(-3.0)).left(px(-2.0)).child(sharex_ui::text_area::wrap_room(&self.prompt, sharex_ui::text_menu::textarea(Textarea::new(&self.prompt).appearance(false).aria_label(tr(t::AnalyzeImageWindow_Prompt)).h_full(), &self.prompt), cx)));
        let prompt_panel = tool_panel(&p)
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(section_heading(tr(t::AnalyzeImageWindow_Prompt), &p))
            .child(self.preset_combo(&p, window, cx))
            .child(prompt_box);
        let left = div().w(px(360.0)).flex_none().flex().flex_col().gap(px(12.0)).child(image_panel).child(prompt_panel);

        let has_result = self.has_result();
        let result_header = div()
            .m(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(section_heading(tr(t::AnalyzeImageWindow_Result), &p).flex_1())
            .child(self.action_button("analyze-options", i::SETTINGS, tr(t::AnalyzeImageWindow_Options), idle, &p, |this, w, cx| this.edit_options(w, cx), cx))
            .child(self.action_button("analyze-copy-all", i::COPY, tr(t::AnalyzeImageWindow_Copy_all), has_result, &p, |this, _, _| this.copy_result(), cx));
        let result_box = fields::text_box_for(&gpui::Focusable::focus_handle(&self.result, cx), true, &p)
            .size_full()
            .items_start()
            .pl(px(0.0))
            .pt(px(0.0))
            .pb(px(4.0))
            .child(
                // `FontSize="15"`: lines 17px apart and the first where the C# one is (measured).
                div()
                    .size_full()
                    .relative()
                    .top(px(-1.0))
                    .left(px(-2.0))
                    .child(sharex_ui::text_area::wrap_room(&self.result, sharex_ui::text_menu::textarea(Textarea::new(&self.result).appearance(false).readonly(true).text_size(px(15.0)).line_height(px(18.0)).aria_label(tr(t::AnalyzeImageWindow_Result)).h_full(), &self.result), cx)),
            );
        let error = (!self.error.is_empty()).then(|| {
            div().absolute().inset_0().flex().items_center().justify_center().child(
                div()
                    .max_w(px(430.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(i::WARNING, 38.0, p.task_cancel_border))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).text_center().child(sharex_ui::line_text::wrapping(self.error.clone()))),
            )
        });
        let result_area = div().flex_1().min_h_0().mx(px(12.0)).mb(px(12.0)).relative().child(result_box).children(error);
        let footer = div()
            .mx(px(12.0))
            .mb(px(12.0))
            .flex()
            .items_center()
            .child(div().flex_1().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.elapsed.clone()))
            .child(self.action_button("analyze-run", i::SPARKLES, tr(t::AnalyzeImageWindow_Analyze_image), self.can_analyze(), &p, |this, w, cx| this.analyze(w, cx), cx));
        let right = tool_panel(&p)
            .p_0()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(result_header)
            .when(self.busy || self.loading, |d| d.child(busy_bar(&p)))
            .child(result_area)
            .child(footer);
        div()
            .id("analyze-image-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.preset_open {
                    this.preset_open = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            // `DragDrop.AllowDrop`: a dropped file is loaded (not analyzed).
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .gap(px(12.0))
            .child(left)
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milliseconds_get_a_thousands_separator() {
        let sep = sharex_core::locale::group_separator();
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234), format!("1{sep}234"));
        assert_eq!(thousands(1234567), format!("1{sep}234{sep}567"));
    }

    #[test]
    fn providers_map_one_to_one() {
        for p in AIProvider::ALL {
            let mut o = AIOptions { provider: *p, ..Default::default() };
            assert!(!request_settings(&o).has_api_key());
            o.openai_api_key = "k".into();
            o.gemini_api_key = "k".into();
            o.openrouter_api_key = "k".into();
            assert!(request_settings(&o).has_api_key());
        }
        assert_eq!(provider(AIProvider::OpenAILegacy), ai::Provider::OpenAILegacy);
    }
}
