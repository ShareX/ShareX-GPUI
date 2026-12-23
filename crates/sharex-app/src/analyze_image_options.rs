//! The Analyze image options (`ShareX.Tools/Tools/AnalyzeImage/AnalyzeImageOptionsWindow.axaml`,
//! `AnalyzeImageOptionsViewModel`): the provider, its API key and model, and the window's behaviour, edited on a copy
//! that Save hands back. A modal dialog of the Analyze image window, centred on it.

use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::analyze_image_window::{auto_combo, provider, request_settings, send};
use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_core::settings::{AIOptions, AIProvider};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::Palette;
use sharex_tools::analyze_image as ai;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::controls::{button_frame, button_icon, button_text, ButtonContent};
use sharex_ui::fields::by_value;
use sharex_ui::{dialog, edit_combo, fields, form, hsla, icon, Theme};
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

type OnClosed = Rc<dyn Fn(Option<AIOptions>, &mut App)>;

/// Opens the dialog over `owner` with a copy of `options`; `on_closed` gets the saved options, or `None` when it was
/// cancelled or closed, or when it could not open. The window opens asynchronously.
pub fn show(options: AIOptions, owner: &mut Window, on_closed: impl Fn(Option<AIOptions>, &mut App) + 'static, cx: &mut App) {
    // Width 650, Height 590, MinWidth 580, MinHeight 540, CenterOwner.
    let dialog_size = size(px(650.0), px(590.0));
    let display = owner.display(cx).map(|d| d.id());
    let owner_bounds = owner.bounds();
    // Centred on the owner's frame where window rectangles are known (Windows, X11), else on its client area.
    let bounds = match crate::platform::placed_window_rect(owner) {
        Some(rect) => sharex_ui::window_place::centered_on_owner(Some(rect), display, dialog_size, cx),
        None => Bounds::new(
            point(
                owner_bounds.origin.x + (owner_bounds.size.width - dialog_size.width) / 2.0,
                owner_bounds.origin.y + (owner_bounds.size.height - dialog_size.height) / 2.0,
            ),
            dialog_size,
        ),
    };
    let title = SharedString::from(tr(t::AnalyzeImageOptionsWindow_ShareX_Analyze_image_options));
    let window_options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(580.0), px(540.0))),
        is_resizable: true,
        display_id: display,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let owner_handle = crate::platform::owner(owner);
    let owner_native = crate::platform::native_handle(owner);
    let on_closed: OnClosed = Rc::new(move |saved, cx| {
        // The owner takes input again before the dialog goes, so Windows activates it.
        sharex_ui::native::set_window_enabled(owner_native, true);
        on_closed(saved, cx);
    });
    let closed = on_closed.clone();
    let failed = on_closed.clone();
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        if let Some(owner) = owner_handle {
            crate::platform::set_owner(window, owner);
        }
        // The caption's close button cancels.
        window.on_window_should_close(cx, move |_, cx| {
            closed(None, cx);
            true
        });
        cx.new(|cx| OptionsDialog::new(options, on_closed, window, cx))
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| match opened {
        Ok(_) => {
            sharex_ui::native::set_window_enabled(owner_native, false);
        }
        Err(e) => {
            log::error!("opening the Analyze image options failed: {e:#}");
            failed(None, cx);
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    Provider,
    Model,
    Reasoning,
    Verbosity,
}

/// The localized name of a provider or a level (`LocalizedDisplayConverter`).
fn display(value: &str) -> &'static str {
    match value {
        "OpenAI" => tr(t::LocalizedDisplayConverter_OpenAI),
        "Gemini" => tr(t::LocalizedDisplayConverter_Gemini),
        "OpenRouter" => tr(t::LocalizedDisplayConverter_OpenRouter),
        "OpenAILegacy" => tr(t::LocalizedDisplayConverter_OpenAI_legacy),
        "minimal" => tr(t::LocalizedDisplayConverter_Minimal),
        "low" => tr(t::LocalizedDisplayConverter_Low),
        "medium" => tr(t::LocalizedDisplayConverter_Medium),
        "high" => tr(t::LocalizedDisplayConverter_High),
        _ => "",
    }
}

struct OptionsDialog {
    options: AIOptions,
    on_closed: OnClosed,
    openai_key: Entity<InputState>,
    openai_model: Entity<InputState>,
    custom_url: Entity<InputState>,
    gemini_key: Entity<InputState>,
    gemini_model: Entity<InputState>,
    openrouter_key: Entity<InputState>,
    openrouter_model: Entity<InputState>,
    openai_models: Vec<String>,
    gemini_models: Vec<String>,
    openrouter_models: Vec<String>,
    popup: Option<Popup>,
    busy: bool,
    status: String,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl OptionsDialog {
    fn new(options: AIOptions, on_closed: OnClosed, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let mut field = |value: &str, masked: bool, set: fn(&mut AIOptions, String), window: &mut Window, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()).masked(masked));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    set(&mut this.options, state.read(cx).value().to_string());
                    cx.notify();
                }
            }));
            state
        };
        let openai_key = field(&options.openai_api_key, true, |o, v| o.openai_api_key = v, window, cx);
        let openai_model = field(&options.openai_model, false, |o, v| o.openai_model = v, window, cx);
        let custom_url = field(&options.openai_custom_url, false, |o, v| o.openai_custom_url = v, window, cx);
        let gemini_key = field(&options.gemini_api_key, true, |o, v| o.gemini_api_key = v, window, cx);
        let gemini_model = field(&options.gemini_model, false, |o, v| o.gemini_model = v, window, cx);
        let openrouter_key = field(&options.openrouter_api_key, true, |o, v| o.openrouter_api_key = v, window, cx);
        let openrouter_model = field(&options.openrouter_model, false, |o, v| o.openrouter_model = v, window, cx);
        Self {
            openai_models: ai::suggested_models(ai::Provider::OpenAI, &options.openai_model),
            gemini_models: ai::suggested_models(ai::Provider::Gemini, &options.gemini_model),
            openrouter_models: ai::suggested_models(ai::Provider::OpenRouter, &options.openrouter_model),
            options,
            on_closed,
            openai_key,
            openai_model,
            custom_url,
            gemini_key,
            gemini_model,
            openrouter_key,
            openrouter_model,
            popup: None,
            busy: false,
            status: String::new(),
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subs: subs,
        }
    }

    /// The provider's model as typed or picked.
    fn set_model(&mut self, value: String) {
        match self.options.provider {
            AIProvider::OpenAI | AIProvider::OpenAILegacy => self.options.openai_model = value,
            AIProvider::Gemini => self.options.gemini_model = value,
            AIProvider::OpenRouter => self.options.openrouter_model = value,
        }
    }

    fn is_openai(&self) -> bool {
        matches!(self.options.provider, AIProvider::OpenAI | AIProvider::OpenAILegacy)
    }

    /// `TestConnectionAsync`.
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = request_settings(&self.options);
        self.busy = true;
        self.status = tr(t::AnalyzeImageOptionsViewModel_Testing).to_string();
        cx.notify();
        let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
        let work = sharex_ui::large_stack::spawn("analyze-image-test", move || {
            let request = match ai::models_request(&settings) {
                Ok(r) => r,
                Err(missing) => return missing_key(missing).to_string(),
            };
            match send(&request, proxy) {
                Ok(r) if (200..300).contains(&r.status) => tr(t::AnalyzeImageService_Connection_OK).to_string(),
                Ok(r) => ai::connection_failure(r.status, &r.status_text, &r.text),
                Err(e) => sharex_uploaders::http::error_chain(&e),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let status = work.await.unwrap_or_else(|e| e.to_string());
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.status = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// `LoadModelsAsync`: OpenAI's models replace the list (other providers load none).
    fn load_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = request_settings(&self.options);
        self.busy = true;
        self.status = tr(t::AnalyzeImageOptionsViewModel_Loading_models).to_string();
        cx.notify();
        let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
        let is_openai = self.is_openai();
        let work = sharex_ui::large_stack::spawn_fallible("analyze-image-models", move || {
            if !is_openai {
                return Ok(Vec::new());
            }
            let request = ai::models_request(&settings).map_err(|m| missing_key(m).to_string())?;
            let r = send(&request, proxy).map_err(|e| sharex_uploaders::http::error_chain(&e))?;
            if !(200..300).contains(&r.status) {
                return Err(format!("Response status code does not indicate success: {} ({}).", r.status, r.status_text));
            }
            ai::parse_models(&r.text).map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(models) if !models.is_empty() => {
                        if !models.contains(&this.options.openai_model) {
                            let first = models[0].clone();
                            this.openai_model.set_text(first.clone(), window, cx);
                            this.options.openai_model = first;
                        }
                        this.status = tr(t::AnalyzeImageOptionsViewModel_Models_loaded).replace("{0}", &models.len().to_string());
                        this.openai_models = models;
                    }
                    Ok(_) => {
                        if this.is_openai() {
                            this.openai_models.clear();
                        }
                        this.status = tr(t::AnalyzeImageOptionsViewModel_No_models_found).to_string();
                    }
                    Err(e) => this.status = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `Save`: everything but the prompt, which the window keeps as it is at that moment.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.on_closed)(Some(self.options.clone()), cx);
        window.remove_window();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.on_closed)(None, cx);
        window.remove_window();
    }

    fn set_popup(&mut self, popup: Popup, open: bool, cx: &mut Context<Self>) {
        if open {
            self.popup = Some(popup);
        } else if self.popup == Some(popup) {
            self.popup = None;
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn icon_button(&self, id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette, f: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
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

    /// A plain `ComboBox` of `values`, shown by their localized names.
    #[allow(clippy::too_many_arguments)]
    fn plain_combo(&self, popup: Popup, id: &'static str, label: &'static str, values: Vec<&'static str>, selected: Option<usize>, set: fn(&mut AIOptions, usize), p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<SharedString> = values.iter().map(|v| SharedString::from(display(v))).collect();
        let open = self.popup == Some(popup);
        let text = selected.and_then(|i| names.get(i).cloned());
        let trigger = sharex_ui::a11y::name(auto_combo(id, text, "", p, window, cx), label).on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
            if this.popup != Some(popup) && sharex_ui::dismiss::just_closed(id, e) {
                return;
            }
            let open = this.popup != Some(popup);
            this.set_popup(popup, open, cx);
        }));
        let select = Rc::new(by_value(cx, move |this: &mut Self, index: usize, _, cx| {
            set(&mut this.options, index);
            this.popup = None;
            cx.notify();
        }));
        let set_open = by_value(cx, move |this: &mut Self, open: bool, _, cx| this.set_popup(popup, open, cx));
        let keys = ComboKeys::new(open, names.clone(), selected, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (trigger, list_keys) = combo::attach(id, trigger, keys, p, window, cx);
        let mut el = div().relative().flex().child(trigger);
        if open {
            let list = form::combo_list(SharedString::from(format!("{id}-list")), names, selected.unwrap_or(usize::MAX), 100.0, list_keys, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    /// An editable `ComboBox` of the provider's models: the model can be typed or picked.
    fn model_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (input, models) = match self.options.provider {
            AIProvider::OpenAI | AIProvider::OpenAILegacy => (self.openai_model.clone(), self.openai_models.clone()),
            AIProvider::Gemini => (self.gemini_model.clone(), self.gemini_models.clone()),
            AIProvider::OpenRouter => (self.openrouter_model.clone(), self.openrouter_models.clone()),
        };
        let open = self.popup == Some(Popup::Model);
        let label = tr(t::AnalyzeImageOptionsWindow_Model);
        let nav = edit_combo::state(SharedString::from(format!("analyze-model-{}", self.options.provider.name())), window, cx);
        let items: Vec<SharedString> = models.iter().cloned().map(SharedString::from).collect();
        let select = {
            let (input, models) = (input.clone(), models.clone());
            // `set_value` sends no change event, so the options take the model here.
            by_value(cx, move |this: &mut Self, i: usize, window, cx| {
                if let Some(m) = models.get(i) {
                    input.set_text(m.clone(), window, cx);
                    this.set_model(m.clone());
                    cx.notify();
                }
            })
        };
        let keys = edit_combo::EditComboKeys {
            open,
            items: items.clone(),
            input: input.clone(),
            set_open: Rc::new(by_value(cx, |this: &mut Self, open: bool, _, cx| this.set_popup(Popup::Model, open, cx))),
            select: Rc::new(select),
        };
        let text = input.read(cx).value();
        let width = fields::edit_combo_width(fields::content_text_width(&text, window));
        let frame = sharex_ui::a11y::name(fields::edit_combo_box(&gpui::Focusable::focus_handle(&input, cx), p).id("analyze-model-box"), label)
            .w(px(width))
            .max_w_full()
            .flex_none()
            .pr_0()
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&input), label), &input)))
            .child(
                div()
                    .id("analyze-model-drop")
                    .w(px(30.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon(i::CHEVRON_DOWN, 14.0, p.text))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        input.update(cx, |s, cx| s.focus(window, cx));
                        let open = this.popup != Some(Popup::Model);
                        this.set_popup(Popup::Model, open, cx);
                    })),
            );
        let (frame, keys) = edit_combo::keyboard(frame, &nav, keys, window, cx);
        let mut el = div().relative().flex().child(frame);
        if open {
            let selected = edit_combo::matching_item(&items, &text).unwrap_or(usize::MAX);
            let models_for_click = models;
            let model_input = keys.input.clone();
            let list = form::combo_list("analyze-model-list", items, selected, width, nav.read(cx).list(), p, by_value(cx, move |this: &mut Self, i: usize, window, cx| {
                if let Some(m) = models_for_click.get(i) {
                    model_input.set_text(m.clone(), window, cx);
                    this.set_model(m.clone());
                }
                this.popup = None;
                cx.notify();
            }));
            let list = edit_combo::list(&nav, keys, list, cx);
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    fn text_box(&self, state: &Entity<InputState>, label: &'static str, placeholder: Option<&'static str>, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .relative()
            .child(form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(state), label), state)))
            .children(placeholder.and_then(|text| fields::watermark(state, text, 8.0, cx)))
    }

    /// A `120,*` row: the `row-label` and its control.
    fn row(label: &'static str, control: impl IntoElement, p: &Palette) -> gpui::Div {
        div().flex().items_center().gap(px(10.0)).child(label_cell(label, 120.0, p)).child(control)
    }

    /// A `*,Auto` row (MinHeight 30) of normal text and a `ToggleSwitch` without its On and Off text.
    fn switch_row(&self, id: &'static str, label: &'static str, on: bool, f: fn(&mut AIOptions, bool), p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        form::switch_row(
            id,
            label,
            on,
            true,
            p,
            cx.listener(move |this, _, _, cx| {
                f(&mut this.options, !on);
                cx.notify();
            }),
        )
    }

    fn provider_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let idle = !self.busy;
        let key_label = tr(t::AnalyzeImageOptionsWindow_API_key);
        match self.options.provider {
            AIProvider::OpenAI | AIProvider::OpenAILegacy => {
                let o = &self.options;
                let effort = ai::REASONING_EFFORTS.iter().position(|v| *v == o.openai_reasoning_effort);
                let verbosity = ai::VERBOSITY_LEVELS.iter().position(|v| *v == o.openai_verbosity);
                tool_panel(p)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_heading(tr(t::AnalyzeImageOptionsWindow_OpenAI), p))
                    .child(Self::row(key_label, self.text_box(&self.openai_key, key_label, None, p, cx), p))
                    .child(Self::row(
                        tr(t::AnalyzeImageOptionsWindow_Model),
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().flex_1().min_w_0().flex().child(self.model_combo(p, window, cx)))
                            .child(self.icon_button("analyze-load-models", i::REFRESH, tr(t::AnalyzeImageOptionsWindow_Load_models), idle, p, |this, w, cx| this.load_models(w, cx), cx)),
                        p,
                    ))
                    .child(Self::row(
                        tr(t::AnalyzeImageOptionsWindow_Custom_base_URL),
                        self.text_box(&self.custom_url, tr(t::AnalyzeImageOptionsWindow_Custom_base_URL), Some(tr(t::AnalyzeImageOptionsWindow_https_api_openai_com)), p, cx),
                        p,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(label_cell(tr(t::AnalyzeImageOptionsWindow_Reasoning), 120.0, p))
                            .child(div().flex_1().min_w_0().flex().child(self.plain_combo(
                                Popup::Reasoning,
                                "analyze-reasoning",
                                tr(t::AnalyzeImageOptionsWindow_Reasoning),
                                ai::REASONING_EFFORTS.to_vec(),
                                effort,
                                |o, i| o.openai_reasoning_effort = ai::REASONING_EFFORTS[i].to_string(),
                                p,
                                window,
                                cx,
                            )))
                            .child(label_cell(tr(t::AnalyzeImageOptionsWindow_Verbosity), 120.0, p))
                            .child(div().flex_1().min_w_0().flex().child(self.plain_combo(
                                Popup::Verbosity,
                                "analyze-verbosity",
                                tr(t::AnalyzeImageOptionsWindow_Verbosity),
                                ai::VERBOSITY_LEVELS.to_vec(),
                                verbosity,
                                |o, i| o.openai_verbosity = ai::VERBOSITY_LEVELS[i].to_string(),
                                p,
                                window,
                                cx,
                            ))),
                    )
            }
            AIProvider::Gemini | AIProvider::OpenRouter => {
                let (title, key) = if self.options.provider == AIProvider::Gemini {
                    (tr(t::AnalyzeImageOptionsWindow_Google_Gemini), &self.gemini_key)
                } else {
                    (tr(t::AnalyzeImageOptionsWindow_OpenRouter), &self.openrouter_key)
                };
                tool_panel(p)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_heading(title, p))
                    .child(Self::row(key_label, self.text_box(key, key_label, None, p, cx), p))
                    .child(Self::row(tr(t::AnalyzeImageOptionsWindow_Model), div().flex_1().min_w_0().flex().child(self.model_combo(p, window, cx)), p))
            }
        }
    }
}

/// `TextBlock.row-label` in a fixed column.
fn label_cell(text: &'static str, width: f32, p: &Palette) -> gpui::Div {
    div().w(px(width)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

fn missing_key(missing: ai::MissingKey) -> &'static str {
    match missing {
        ai::MissingKey::OpenAI => tr(t::AnalyzeImageService_Missing_OpenAI_API_key),
        ai::MissingKey::Gemini => tr(t::AnalyzeImageService_Missing_Gemini_API_key),
        ai::MissingKey::OpenRouter => tr(t::AnalyzeImageService_Missing_OpenRouter_API_key),
        ai::MissingKey::Provider => tr(t::AnalyzeImageService_Select_provider_first),
    }
}

impl Render for OptionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.busy;
        let providers: Vec<&'static str> = AIProvider::ALL.iter().map(|v| v.name()).collect();
        let provider_row = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(label_cell(tr(t::AnalyzeImageOptionsWindow_Provider), 100.0, &p))
            .child(div().flex_1().min_w_0().flex().child(self.plain_combo(
                Popup::Provider,
                "analyze-provider",
                tr(t::AnalyzeImageOptionsWindow_Provider),
                providers,
                Some(self.options.provider.index()),
                |o, i| o.provider = AIProvider::ALL[i],
                &p,
                window,
                cx,
            )))
            .child(
                self.icon_button("analyze-api-key-page", i::KEY, tr(t::AnalyzeImageOptionsWindow_API_key_page), true, &p, |this, _, _| {
                    sharex_core::shell::open_url(ai::api_key_page(provider(this.options.provider)))
                }, cx)
                .button_tip(tr(t::AnalyzeImageOptionsWindow_Get_API_key)),
            );
        let o = &self.options;
        let behavior = tool_panel(&p)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_heading(tr(t::AnalyzeImageOptionsWindow_Behavior), &p))
            .child(self.switch_row("analyze-auto-region", tr(t::AnalyzeImageOptionsWindow_Capture_a_region_when_opened_without_an_image), o.auto_start_region, |o, v| o.auto_start_region = v, &p, cx))
            .child(self.switch_row("analyze-auto-analyze", tr(t::AnalyzeImageOptionsWindow_Analyze_automatically_when_opened), o.auto_start_analyze, |o, v| o.auto_start_analyze = v, &p, cx))
            .child(self.switch_row("analyze-auto-copy", tr(t::AnalyzeImageOptionsWindow_Copy_result_automatically), o.auto_copy_result, |o, v| o.auto_copy_result = v, &p, cx));
        let options_scroll = sharex_ui::focus::keyed_scroll("analyze-options-scroll", window, cx);
        let body = div()
            .id("analyze-options-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&options_scroll)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.provider_panel(&p, window, cx))
            .child(behavior)
            .vertical_scroll_bar(&options_scroll, cx);
        let text_button = |id: &'static str, label: &'static str, f: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>| {
            sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::Text, idle, &p), label)
                .flex_none()
                .child(label)
                .when(idle, |d| d.on_click(cx.listener(move |this, _, window, cx| f(this, window, cx))))
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(self.icon_button("analyze-test-connection", i::PLUG, tr(t::AnalyzeImageOptionsWindow_Test_connection), idle, &p, |this, w, cx| this.test_connection(w, cx), cx))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.status.clone()))
            .child(text_button("analyze-options-save", tr(t::AnalyzeImageOptionsWindow_Save), |this, w, cx| this.save(w, cx), cx))
            .child(text_button("analyze-options-cancel", tr(t::AnalyzeImageOptionsWindow_Cancel), |this, w, cx| this.cancel(w, cx), cx));
        div()
            .id("analyze-image-options")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.popup.is_some() {
                    this.popup = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(provider_row)
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_and_levels_have_their_display_names() {
        assert_eq!(display("OpenAILegacy"), "OpenAI (legacy)");
        assert_eq!(display("minimal"), "Minimal");
        for p in AIProvider::ALL {
            assert!(!display(p.name()).is_empty());
        }
    }

    #[test]
    fn the_default_models_are_among_the_suggested_ones() {
        let o = sharex_core::settings::task::AIOptions::default();
        for (provider, model) in [
            (ai::Provider::OpenAI, &o.openai_model),
            (ai::Provider::Gemini, &o.gemini_model),
            (ai::Provider::OpenRouter, &o.openrouter_model),
        ] {
            assert!(ai::suggested_models(provider, "").contains(model), "{model}");
        }
    }
}
