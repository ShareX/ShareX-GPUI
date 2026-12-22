//! The Video converter window (`ShareX.Tools/Tools/VideoConverter/VideoConverterWindow.axaml`,
//! `VideoConverterViewModel`, `TaskHelpers.OpenVideoConverter`): an input file, the encoder and its quality on the
//! left, the output folder and name on the right, the converted file's details, and Start or Stop encoding below. The
//! conversion runs `sharex_tools::video_converter` on a background thread; the options are the task's tools settings
//! (`VideoConverterOptions`), saved as they change. Closing the window stops a conversion (`Dispose`).

use sharex_core::files::file_stem;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, ClickEvent, Context, Entity, ExternalPaths, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::settings::task::{ConverterVideoCodecs, VideoConverterOptions};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::video_converter::{self as vc, Codec, Outcome, OutputInfo};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_icon, button_text, ButtonContent};
use sharex_ui::form::{check_box_with, combo_list};
use sharex_ui::slider::Slider;
use sharex_ui::{dialog, fields, hsla, Theme};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

fn stored_options(task: &TaskSettings, cx: &App) -> VideoConverterOptions {
    AppState::get(cx).tools_owner(task).tools().video_converter_options
}

fn save_options(task: &TaskSettings, options: &VideoConverterOptions, cx: &mut App) {
    let settings = AppState::get_mut(cx).tools_owner_mut(task);
    settings.tools_settings.get_or_insert_with(Default::default).video_converter_options = options.clone();
}

pub(crate) fn codec_of(c: ConverterVideoCodecs) -> Codec {
    Codec::ALL[c.index().min(Codec::ALL.len() - 1)]
}

fn setting_of(c: Codec) -> ConverterVideoCodecs {
    let index = Codec::ALL.iter().position(|x| *x == c).unwrap_or(0);
    ConverterVideoCodecs::ALL[index]
}

/// `TaskHelpers.OpenVideoConverter(filePath)`: FFmpeg first, then the window, with `file` loaded when given.
pub fn show(file: Option<PathBuf>, task: TaskSettings, cx: &mut App) {
    let Some(ffmpeg) = crate::video_thumbnailer_window::check_ffmpeg(&task, cx) else { return };
    let options = stored_options(&task, cx);
    // Width 850, Height 550, MinWidth 700, MinHeight 550, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(850.0), px(550.0)), cx);
    let title = SharedString::from(tr(t::VideoConverterWindow_ShareX_Video_Converter));
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(700.0), px(550.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = VideoConverterWindow::new(task, ffmpeg, options, window, cx);
            if let Some(file) = file {
                view.load_input(file, window, cx);
            }
            view
        })
    });
    sharex_ui::open_detached(opened, "Video converter", cx);
}

pub struct VideoConverterWindow {
    task: TaskSettings,
    ffmpeg: PathBuf,
    options: VideoConverterOptions,
    folder: Entity<InputState>,
    name: Entity<InputState>,
    bitrate: Entity<InputState>,
    codec_open: bool,
    encoding: bool,
    stop: Option<Arc<AtomicBool>>,
    progress: f64,
    status: String,
    output_info: Option<OutputInfo>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// `NumericUpDown Minimum="100" Maximum="100000" Increment="100"`.
const BITRATE_RANGE: (i32, i32) = (100, 100_000);

pub(crate) fn parse_bitrate(text: &str) -> Option<i32> {
    let v = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some((v.round() as i64).clamp(BITRATE_RANGE.0 as i64, BITRATE_RANGE.1 as i64) as i32)
}

impl VideoConverterWindow {
    fn new(task: TaskSettings, ffmpeg: PathBuf, options: VideoConverterOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(options.output_folder_path.clone()));
        let name = cx.new(|cx| InputState::new(window, cx).default_value(options.output_file_name.clone()));
        let bitrate = cx.new(|cx| InputState::new(window, cx).default_value(options.video_quality_bitrate.clamp(BITRATE_RANGE.0, BITRATE_RANGE.1).to_string()));
        sharex_ui::text_undo::number_box(&bitrate, cx);
        let subscriptions = vec![
            cx.subscribe_in(&folder, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    let v = state.read(cx).value().to_string();
                    this.update(cx, |o| o.output_folder_path = v);
                }
            }),
            cx.subscribe_in(&name, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    let v = state.read(cx).value().to_string();
                    this.update(cx, |o| o.output_file_name = v);
                }
            }),
            cx.subscribe_in(&bitrate, window, |this: &mut Self, state, e: &InputEvent, window, cx| match e {
                InputEvent::Change => {
                    if let Some(v) = parse_bitrate(&state.read(cx).value()) {
                        this.update(cx, |o| o.video_quality_bitrate = v);
                    }
                }
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let v = this.options.video_quality_bitrate.clamp(BITRATE_RANGE.0, BITRATE_RANGE.1).to_string();
                    state.set_text_if_changed(v, window, cx);
                }
                _ => {}
            }),
        ];
        let status = if options.input_file_path.trim().is_empty() { tr(t::VideoConverterViewModel_Choose_video_or_animation).to_owned() } else { String::new() };
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            // `Closed += Dispose`: a conversion in progress is stopped.
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, _| {
                    if let Some(stop) = &this.stop {
                        stop.store(true, Ordering::Relaxed);
                    }
                });
            }
            true
        });
        Self {
            task,
            ffmpeg,
            options,
            folder,
            name,
            bitrate,
            codec_open: false,
            encoding: false,
            stop: None,
            progress: 0.0,
            status,
            output_info: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subscriptions: subscriptions,
        }
    }

    /// `SettingsValueChanged`: the options are written back as they change.
    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut VideoConverterOptions)) {
        f(&mut self.options);
        save_options(&self.task, &self.options, cx);
        cx.notify();
    }

    fn codec(&self) -> Codec {
        codec_of(self.options.video_codec)
    }

    fn output_path(&self) -> Option<PathBuf> {
        vc::output_file_path(&self.options.output_folder_path, &self.options.output_file_name, self.codec())
    }

    /// `LoadInput`: the folder and name filled in when empty, the result cleared.
    fn load_input(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.options.output_folder_path.trim().is_empty().then(|| path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        let name = self.options.output_file_name.trim().is_empty().then(|| format!("{}-output", file_stem(&path)));
        if let Some(f) = &folder {
            self.folder.set_text(f.clone(), window, cx);
        }
        if let Some(n) = &name {
            self.name.set_text(n.clone(), window, cx);
        }
        self.output_info = None;
        self.status.clear();
        self.update(cx, |o| {
            o.input_file_path = path.to_string_lossy().into_owned();
            if let Some(f) = folder {
                o.output_folder_path = f;
            }
            if let Some(n) = name {
                o.output_file_name = n;
            }
        });
    }

    fn browse_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.encoding {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::video_converter_types()).start_folder_opt(sharex_ui::open_dialog::folder_of(&self.options.input_file_path)).title(tr(t::VideoConverterViewModel_Select_input_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.load_input(path, window, cx));
            }
        })
        .detach();
    }

    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.encoding {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().start_folder_opt(sharex_ui::open_dialog::existing_folder(&self.options.output_folder_path)).title(tr(t::VideoConverterViewModel_Select_output_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| {
                    let text = path.to_string_lossy().into_owned();
                    this.folder.set_text(text.clone(), window, cx);
                    this.update(cx, |o| o.output_folder_path = text);
                });
            }
        })
        .detach();
    }

    /// `StartEncodingAsync`: the input, folder and name checked first.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.encoding {
            return;
        }
        let input = PathBuf::from(&self.options.input_file_path);
        if !input.is_file() {
            self.status = tr(t::VideoConverterViewModel_Select_existing_input).to_owned();
            return cx.notify();
        }
        if self.options.output_folder_path.trim().is_empty() || !PathBuf::from(&self.options.output_folder_path).is_dir() {
            self.status = tr(t::VideoConverterViewModel_Select_existing_output).to_owned();
            return cx.notify();
        }
        let Some(output) = self.output_path() else {
            self.status = tr(t::VideoConverterViewModel_Enter_output_name).to_owned();
            return cx.notify();
        };
        let settings = vc::Settings {
            input,
            codec: self.codec(),
            use_bitrate: self.options.video_quality_use_bitrate,
            quality: self.options.video_quality,
            bitrate: self.options.video_quality_bitrate,
        };
        let args = vc::build_args(&settings, &output);
        self.encoding = true;
        self.progress = 0.0;
        self.output_info = None;
        self.status = tr(t::VideoConverterViewModel_Converting).to_owned();
        self.codec_open = false;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        cx.notify();
        let ffmpeg = self.ffmpeg.clone();
        let auto_open = self.options.auto_open_folder;
        let (tx, rx) = async_channel::unbounded::<f64>();
        let target = output.clone();
        let work = sharex_ui::large_stack::spawn_fallible("video-converter", move || {
            vc::convert(
                &ffmpeg,
                &args,
                &target,
                stop,
                |p| {
                    let _ = tx.try_send(p);
                },
                // `OpenFolderWithFile` right after FFmpeg succeeded, whether the window is still open or not.
                || {
                    if auto_open {
                        sharex_core::shell::show_in_explorer(&target);
                    }
                },
            )
        });
        cx.spawn(async move |this, cx| {
            while let Ok(p) = rx.recv().await {
                if this.update(cx, |this, cx| {
                    this.progress = p;
                    cx.notify();
                })
                .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let _ = this.update(cx, |this, cx| {
                this.encoding = false;
                this.stop = None;
                match outcome {
                    Ok(Outcome::Succeeded(info)) => {
                        this.progress = 100.0;
                        this.output_info = info;
                        this.status = tr(t::VideoConverterViewModel_Conversion_complete).replace("{0}", &output.display().to_string());
                    }
                    Ok(Outcome::Stopped) => {
                        this.progress = 0.0;
                        this.status = tr(t::VideoConverterViewModel_Conversion_stopped).to_owned();
                    }
                    Ok(Outcome::Failed(Some(message))) => {
                        this.progress = 0.0;
                        this.status = tr(t::VideoConverterViewModel_Conversion_failed_message).replace("{0}", &message);
                    }
                    Err(e) => {
                        this.progress = 0.0;
                        this.status = tr(t::VideoConverterViewModel_Conversion_failed_message).replace("{0}", &e.to_string());
                    }
                    Ok(Outcome::Failed(None)) => {
                        this.progress = 0.0;
                        this.status = tr(t::VideoConverterViewModel_Conversion_failed).to_owned();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `StopEncoding`.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = &self.stop {
            self.status = tr(t::VideoConverterViewModel_Stopping).to_owned();
            stop.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn step_bitrate(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let v = (self.options.video_quality_bitrate + if up { 100 } else { -100 }).clamp(BITRATE_RANGE.0, BITRATE_RANGE.1);
        self.bitrate.set_text(v.to_string(), window, cx);
        self.update(cx, |o| o.video_quality_bitrate = v);
    }

    fn codec_combo(&self, enabled: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = "vc-codec";
        let names: Vec<SharedString> = Codec::ALL.iter().map(|c| SharedString::from(c.display_name())).collect();
        let selected = self.options.video_codec.index();
        let open = self.codec_open;
        let select = Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.codec_open = false;
            if let Some(c) = Codec::ALL.get(index) {
                let codec = *c;
                // `OnSelectedCodecChanged`: the quality kept inside the new encoder's range.
                let (min, max) = codec.quality_range();
                this.update(cx, |o| {
                    o.video_codec = setting_of(codec);
                    o.video_quality = o.video_quality.clamp(min, max);
                });
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.codec_open = open;
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        let trigger = sharex_ui::a11y::name(fields::combo(id, names.get(selected).cloned(), "", enabled, p), tr(t::VideoConverterWindow_Video_encoder))
            .w_full()
            .font_weight(FontWeight::SEMIBOLD)
            .when(enabled, |d| {
                d.on_click(cx.listener(|this, e, _, cx| {
                    if sharex_ui::dismiss::just_closed("vc-codec", e) {
                        return;
                    }
                    this.codec_open = !this.codec_open;
                    cx.notify();
                }))
            });
        let mut el = div().relative().w_full().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1());
        if open && enabled {
            let list = combo_list("vc-codec-list", names, selected, 200.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    fn bitrate_box(&self, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let state = self.bitrate.clone();
        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_bitrate(up, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = self.options.video_quality_bitrate;
        let (can_up, can_down) = (enabled && value < BITRATE_RANGE.1, enabled && value > BITRATE_RANGE.0);
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .pr(px(0.0))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0().disabled(!enabled), tr(t::VideoConverterWindow_Target_bitrate)).text_center(), &state)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button("vc-bitrate-up", true, can_up, p, step(true)))
                    .child(sharex_ui::form::spin_button("vc-bitrate-down", false, can_down, p, step(false))),
            )
            .into_any_element()
    }

    /// A `TextBox` named `name`, with `placeholder` drawn as a [`fields::watermark`] (inside the box, so a disabled one dims it with the text).
    fn text_input(&self, state: &Entity<InputState>, name: &'static str, placeholder: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::AnyElement {
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .relative()
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0().disabled(!enabled), name), state)))
            .children(fields::watermark(state, placeholder, 8.0, cx))
            .into_any_element()
    }
}

fn panel(p: &Palette, padding: f32) -> gpui::Div {
    div().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).p(px(padding))
}

/// `TextBlock.section-heading` of this window: 15px, the text colour, 10 below.
fn heading(text: &'static str, p: &Palette) -> gpui::Div {
    div().text_size(px(15.0)).text_color(hsla(p.text)).mb(px(10.0)).child(text)
}

/// `TextBlock.field-label`: Normal, secondary, 5 below.
fn field_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).mb(px(5.0)).child(text)
}

fn text_button(id: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::Text, enabled, p), label).flex_none().child(label)
}

impl Render for VideoConverterWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.encoding;
        let o = self.options.clone();
        let codec = self.codec();
        let binary = AppState::get(cx).config.binary_units;

        let input_text = if o.input_file_path.trim().is_empty() { tr(t::VideoConverterViewModel_No_file_selected).to_owned() } else { o.input_file_path.clone() };
        let input_panel = panel(&p, 12.0)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_none().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(t::VideoConverterWindow_Input_file)))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(input_text))
            .child(text_button("vc-browse", tr(t::VideoConverterWindow_Browse), idle, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse_input(w, cx)))));

        // `ShowsQualityControls`, `CanChooseRateControl`, `ShowsQualitySlider` and `ShowsBitrate`.
        let quality_controls = codec.has_quality_controls();
        let rate_control = codec.can_choose_rate_control();
        let shows_slider = rate_control && !o.video_quality_use_bitrate;
        let shows_bitrate = quality_controls && (!rate_control || o.video_quality_use_bitrate);
        let (qmin, qmax) = codec.quality_range();
        let quality = o.video_quality.clamp(qmin, qmax);
        let mut quality_section = div().flex().flex_col().child(heading(tr(t::VideoConverterWindow_Quality), &p));
        if rate_control {
            let view = cx.entity().downgrade();
            let on = o.video_quality_use_bitrate;
            quality_section = quality_section.child(
                div().flex().mb(px(10.0)).child(
                    check_box_with("vc-use-bitrate", div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(tr(t::VideoConverterWindow_Use_a_target_bitrate)), on, idle, &p, move |v, _, cx| {
                        let _ = view.update(cx, |this, cx| this.update(cx, |o| o.video_quality_use_bitrate = v));
                    }),
                ),
            );
        }
        if shows_slider {
            let slider = Slider::new("vc-quality", quality as f32, qmin as f32, qmax as f32)
                .name(tr(t::VideoConverterWindow_Constant_quality))
                .step(1.0)
                .fill()
                // Fluent's horizontal slider: 50 high with its 2px track.
                .height(50.0)
                .track(sharex_ui::slider::fluent_track(&p))
                .track_height(2.0);
            // `IsEnabled="{Binding IsIdle}"`: no change while it encodes, by the pointer or the keyboard.
            let slider = if idle {
                slider.on_change(fields::by_value(cx, |this: &mut Self, v: f32, _, cx| {
                    let v = v.round() as i32;
                    this.update(cx, |o| o.video_quality = v);
                }))
            } else {
                slider
            };
            quality_section = quality_section
                .child(div().flex().items_center().child(div().flex_1().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(t::VideoConverterWindow_Constant_quality))).child(div().child(quality.to_string())))
                .child(div().relative().when(!idle, |d| d.opacity(0.5)).child(slider).when(!idle, |d| d.child(div().id("vc-quality-disabled").absolute().inset_0().occlude())))
                .child(
                    div()
                        .flex()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::NORMAL)
                        .child(div().flex_1().child(tr(t::VideoConverterWindow_Higher_quality)))
                        .child(div().flex_1().flex().justify_end().child(tr(t::VideoConverterWindow_Smaller_file))),
                );
        }
        if shows_bitrate {
            quality_section = quality_section.child(field_label(tr(t::VideoConverterWindow_Target_bitrate), &p)).child(
                div().flex().items_center().gap(px(8.0)).child(self.bitrate_box(idle, &p, cx)).child(div().flex_none().font_weight(FontWeight::NORMAL).child(tr(t::VideoConverterWindow_kbps))),
            );
        }
        let encoding_panel = panel(&p, 16.0)
            .w(px(360.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(div().flex().flex_col().child(heading(tr(t::VideoConverterWindow_Encoding), &p)).child(field_label(tr(t::VideoConverterWindow_Video_encoder), &p)).child(self.codec_combo(idle, &p, window, cx)))
            .when(quality_controls, |d| d.child(quality_section));

        let output_text = self.output_path().map(|p| p.display().to_string()).unwrap_or_default();
        let auto_open = {
            let view = cx.entity().downgrade();
            // A `TextBlock` label: ShareX's font at Normal weight.
            check_box_with("vc-auto-open", div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(t::VideoConverterWindow_Open_the_output_folder_when_finished))), o.auto_open_folder, idle, &p, move |v, _, cx| {
                let _ = view.update(cx, |this, cx| this.update(cx, |o| o.auto_open_folder = v));
            })
        };
        let browse_folder = sharex_ui::a11y::name(dialog::button_for("vc-browse-folder", ButtonContent::TextBlock, idle, &p), tr(t::VideoConverterWindow_Choose_an_output_folder))
            .flex_none()
            .child(button_icon(i::FOLDER_OPEN, 13.0, false, idle, &p))
            .when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse_folder(w, cx))));
        let output_panel = panel(&p, 16.0)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(heading(tr(t::VideoConverterWindow_Output), &p))
            .child(field_label(tr(t::VideoConverterWindow_Folder), &p))
            .child(div().flex().items_center().gap(px(8.0)).mb(px(12.0)).child(self.text_input(&self.folder, tr(t::VideoConverterWindow_Folder), tr(t::VideoConverterWindow_Choose_an_output_folder), idle, &p, cx)).child(browse_folder))
            .child(field_label(tr(t::VideoConverterWindow_File_name), &p))
            .child(div().flex().mb(px(8.0)).child(self.text_input(&self.name, tr(t::VideoConverterWindow_File_name), tr(t::VideoConverterWindow_video_output), idle, &p, cx)))
            .child(div().mb(px(12.0)).min_h(px(18.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(output_text))
            .child(div().flex().child(auto_open));

        // The Result panel: `-` until a file is converted.
        let info = self.output_info.clone();
        let has_info = info.is_some();
        let value = |text: String| div().text_size(px(15.0)).text_color(hsla(if has_info { p.text } else { p.text_secondary })).child(text);
        let bitrate_text = info.as_ref().and_then(|i| i.bitrate_kbps).map_or("-".to_owned(), |b| format!("{} {}", sharex_core::locale::number(b.round() as i64), tr(t::VideoConverterWindow_kbps)));
        let size_text = info.as_ref().map_or("-".to_owned(), |i| crate::main_window::size_string(i.file_size, binary));
        let resolution_text = info.as_ref().and_then(|i| i.resolution).map_or("-".to_owned(), |(w, h)| format!("{w} × {h}"));
        let result_column = |label: &'static str, text: String| div().flex_1().min_w_0().flex().flex_col().child(field_label(label, &p)).child(value(text));
        let result_panel = panel(&p, 0.0)
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(24.0))
            .child(div().flex_none().mr(px(12.0)).text_size(px(15.0)).text_color(hsla(p.text)).child(tr(t::VideoConverterWindow_Result)))
            .child(result_column(tr(t::VideoConverterWindow_Average_bitrate), bitrate_text))
            .child(result_column(tr(t::VideoConverterWindow_File_size), size_text))
            .child(result_column(tr(t::VideoConverterWindow_Resolution), resolution_text));

        let action = if idle {
            let label = tr(t::VideoConverterWindow_Start_encoding);
            sharex_ui::a11y::name(dialog::button_for("vc-start", ButtonContent::TextBlock, true, &p), label)
                .flex_none()
                .gap(px(8.0))
                .text_color(hsla(button_text(ButtonContent::TextBlock, true, &p).rest))
                .child(button_icon(i::PLAY, 13.0, false, true, &p))
                .child(div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(label))
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        } else {
            let label = tr(t::VideoConverterWindow_Stop_encoding);
            sharex_ui::a11y::name(dialog::button_for("vc-stop", ButtonContent::TextBlock, true, &p), label)
                .flex_none()
                .gap(px(8.0))
                .text_color(hsla(button_text(ButtonContent::TextBlock, true, &p).rest))
                .child(button_icon(i::STOP, 13.0, false, true, &p))
                .child(div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(label))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        };
        let track = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
        let footer = div()
            .flex()
            .flex_col()
            .when(self.encoding, |d| {
                d.child(div().h(px(6.0)).mb(px(8.0)).rounded(px(3.0)).bg(hsla(track)).overflow_hidden().child(div().h_full().w(gpui::relative((self.progress / 100.0) as f32)).bg(sharex_ui::accent_gradient(&p))))
            })
            .child(div().flex().items_center().gap(px(12.0)).child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(self.status.clone()))).child(action));

        div()
            .id("video-converter")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // `OnDrop`: the first dropped file, while idle.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if !this.encoding
                    && let Some(file) = paths.paths().iter().find(|p| p.is_file()).cloned()
                {
                    this.load_input(file, window, cx);
                }
            }))
            .child(
                div()
                    .size_full()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(input_panel)
                    .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(encoding_panel).child(output_panel))
                    .child(result_panel)
                    .child(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_settings_round_trip() {
        for c in Codec::ALL {
            assert_eq!(codec_of(setting_of(c)), c);
        }
        assert_eq!(codec_of(ConverterVideoCodecs::hevc_qsv), Codec::HevcQsv);
    }

    #[test]
    fn bitrate_keeps_its_range() {
        assert_eq!(parse_bitrate("50"), Some(100));
        assert_eq!(parse_bitrate("2500.4"), Some(2500));
        assert_eq!(parse_bitrate("1e9"), Some(100_000));
        assert_eq!(parse_bitrate("x"), None);
    }
}
