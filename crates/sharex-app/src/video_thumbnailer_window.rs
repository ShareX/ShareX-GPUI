//! The Video thumbnailer window (`ShareX.Tools/Tools/VideoThumbnailer/VideoThumbnailerWindow.axaml`,
//! `VideoThumbnailerViewModel`, `TaskHelpers.OpenVideoThumbnailer`): a video, the thumbnail and output options on the
//! left, the contact sheet options on the right, and Create thumbnails below. The frames come from
//! `sharex_tools::video_thumbnailer` on a background thread; the options are the task's tools settings
//! (`VideoThumbnailOptions`), saved as they change. Created thumbnails are uploaded with the task when Upload is on.

use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{action_button, section_heading, text_button, tool_panel};
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, ClickEvent, Context, Entity, ExternalPaths, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::enums::ImageFormat;
use sharex_core::settings::task::{ThumbnailLocationType, VideoThumbnailOptions};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tools as t, tr};
use sharex_theme::Palette;
use sharex_tools::video_thumbnailer::{self as thumbs, Location, Options};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::form::{combo_list_weighted, switch_row};
use sharex_ui::{fields, hsla, Theme};
use std::path::PathBuf;
use std::cell::Cell;
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

/// The FFmpeg executable the task uses, found or not.
pub(crate) fn ffmpeg_path(task: &TaskSettings, cx: &App) -> PathBuf {
    let state = AppState::get(cx);
    let app = sharex_core::paths::application_folder();
    sharex_record::ffmpeg::resolve_ffmpeg_path(&task.capture().ffmpeg_options, Some(&state.paths.personal_folder), Some(&app))
}

/// `CheckFFmpeg`: the FFmpeg executable the task uses, or a message saying it is missing.
pub(crate) fn check_ffmpeg(task: &TaskSettings, cx: &mut App) -> Option<PathBuf> {
    let path = ffmpeg_path(task, cx);
    if path.is_file() {
        return Some(path);
    }
    let text = format!("{}\r\n{}", tr(m::FFmpegDoesNotExistAtTheFollowingPath), path.display());
    let msg = crate::message_box::MessageBox::new(text, format!("ShareX - {}", tr(m::FFmpegIsMissing)), crate::message_box::Buttons::Ok)
        .icon(crate::message_box::Icon::Warning);
    crate::message_box::show_over_active(msg, |_, _, _| {}, cx);
    None
}

fn stored_options(task: &TaskSettings, cx: &App) -> VideoThumbnailOptions {
    AppState::get(cx).tools_owner(task).tools().video_thumbnail_options
}

fn save_options(task: &TaskSettings, options: &VideoThumbnailOptions, cx: &mut App) {
    let settings = AppState::get_mut(cx).tools_owner_mut(task);
    settings.tools_settings.get_or_insert_with(Default::default).video_thumbnail_options = options.clone();
}

/// `TaskHelpers.OpenVideoThumbnailer`: FFmpeg first, then the window with the task's options, their default folder the
/// task's screenshots folder.
pub fn show(task: TaskSettings, cx: &mut App) {
    let Some(ffmpeg) = check_ffmpeg(&task, cx) else { return };
    let mut options = stored_options(&task, cx);
    {
        let state = AppState::get(cx);
        let folder = if state.paths.sandbox {
            crate::state::sandbox_temp_folder()
        } else {
            sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, &task, &Default::default())
        };
        options.default_output_directory = folder.to_string_lossy().into_owned();
    }
    save_options(&task, &options, cx);
    // Width 900, Height 650, MinWidth 760, MinHeight 580, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(650.0)), cx);
    let title = SharedString::from(tr(t::VideoThumbnailerWindow_ShareX_Video_Thumbnailer));
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(580.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| VideoThumbnailerWindow::new(task, ffmpeg, options, window, cx))
    });
    sharex_ui::open_detached(opened, "Video thumbnailer", cx);
}

/// A `NumericUpDown` of the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Number {
    Count,
    MaxWidth,
    Columns,
    Padding,
    Spacing,
}

impl Number {
    const ALL: [Number; 5] = [Number::Count, Number::MaxWidth, Number::Columns, Number::Padding, Number::Spacing];

    fn id(self) -> &'static str {
        match self {
            Number::Count => "vt-count",
            Number::MaxWidth => "vt-max-width",
            Number::Columns => "vt-columns",
            Number::Padding => "vt-padding",
            Number::Spacing => "vt-spacing",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Number::Count => tr(t::VideoThumbnailerWindow_Count),
            Number::MaxWidth => tr(t::VideoThumbnailerWindow_Maximum_width),
            Number::Columns => tr(t::VideoThumbnailerWindow_Columns),
            Number::Padding => tr(t::VideoThumbnailerWindow_Outer_padding),
            Number::Spacing => tr(t::VideoThumbnailerWindow_Thumbnail_spacing),
        }
    }

    /// `Minimum` and `Maximum`.
    pub(crate) fn range(self) -> (i32, i32) {
        match self {
            Number::Count => (1, 100),
            Number::MaxWidth => (0, 10000),
            Number::Columns => (1, 20),
            Number::Padding | Number::Spacing => (0, 500),
        }
    }

    fn get(self, o: &VideoThumbnailOptions) -> i32 {
        match self {
            Number::Count => o.thumbnail_count,
            Number::MaxWidth => o.max_thumbnail_width,
            Number::Columns => o.column_count,
            Number::Padding => o.padding,
            Number::Spacing => o.spacing,
        }
    }

    fn set(self, o: &mut VideoThumbnailOptions, v: i32) {
        match self {
            Number::Count => o.thumbnail_count = v,
            Number::MaxWidth => o.max_thumbnail_width = v,
            Number::Columns => o.column_count = v,
            Number::Padding => o.padding = v,
            Number::Spacing => o.spacing = v,
        }
    }

    pub(crate) fn clamp(self, v: i32) -> i32 {
        let (min, max) = self.range();
        v.clamp(min, max)
    }

    /// `FormatString="0"`: a whole number in range; text that is not a number keeps the last value.
    pub(crate) fn parse(self, text: &str) -> Option<i32> {
        let v = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
        Some(self.clamp(v.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32))
    }
}

const OUTPUTS: [ThumbnailLocationType; 3] = [ThumbnailLocationType::DefaultFolder, ThumbnailLocationType::ParentFolder, ThumbnailLocationType::CustomFolder];

fn output_name(l: ThumbnailLocationType) -> &'static str {
    match l {
        ThumbnailLocationType::DefaultFolder => tr(t::VideoThumbnailerViewModel_Default_screenshots_folder),
        ThumbnailLocationType::ParentFolder => tr(t::VideoThumbnailerViewModel_Same_folder_as_video),
        ThumbnailLocationType::CustomFolder => tr(t::VideoThumbnailerViewModel_Custom_folder),
    }
}

/// `EImageFormat`'s descriptions.
fn format_name(f: ImageFormat) -> &'static str {
    match f {
        ImageFormat::PNG => "PNG",
        ImageFormat::JPEG => "JPEG",
        ImageFormat::WEBP => "WebP",
        ImageFormat::GIF => "GIF",
        ImageFormat::BMP => "BMP",
    }
}

/// `EImageFormat.GetFileExtension`.
pub(crate) fn format_extension(f: ImageFormat) -> &'static str {
    match f {
        ImageFormat::PNG => "png",
        ImageFormat::JPEG => "jpg",
        ImageFormat::WEBP => "webp",
        ImageFormat::GIF => "gif",
        ImageFormat::BMP => "bmp",
    }
}

/// The thumbnailer's options from the settings.
pub(crate) fn tool_options(o: &VideoThumbnailOptions) -> Options {
    Options {
        location: match o.output_location {
            ThumbnailLocationType::DefaultFolder => Location::DefaultFolder,
            ThumbnailLocationType::ParentFolder => Location::ParentFolder,
            ThumbnailLocationType::CustomFolder => Location::CustomFolder,
        },
        default_folder: PathBuf::from(&o.default_output_directory),
        custom_folder: PathBuf::from(sharex_core::paths::expand_folder_variables(&o.custom_output_directory)),
        extension: format_extension(o.image_format).to_owned(),
        count: o.thumbnail_count.max(1) as u32,
        filename_suffix: o.filename_suffix.clone(),
        random_frame: o.random_frame,
        keep_screenshots: o.keep_screenshots,
        max_thumbnail_width: o.max_thumbnail_width.max(0) as u32,
        combine: o.combine_screenshots,
        padding: o.padding.max(0) as u32,
        spacing: o.spacing.max(0) as u32,
        columns: o.column_count.max(1) as u32,
        add_video_info: o.add_video_info,
        add_timestamp: o.add_timestamp,
        draw_shadow: o.draw_shadow,
        draw_border: o.draw_border,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenCombo {
    Format,
    Output,
}

pub struct VideoThumbnailerWindow {
    task: TaskSettings,
    ffmpeg: PathBuf,
    options: VideoThumbnailOptions,
    numbers: Vec<Entity<InputState>>,
    suffix: Entity<InputState>,
    custom_folder: Entity<InputState>,
    open_combo: Option<OpenCombo>,
    busy: bool,
    progress: (u32, u32),
    error: String,
    focus: FocusHandle,
    /// The height the contact sheet's option rows are stretched to, as laid out last frame ([`sheet_rows`]).
    sheet_height: Rc<Cell<f32>>,
    /// The Thumbnails panel's rows, measured for the gaps its `Grid` leaves.
    thumbnail_rows: sharex_ui::layout_round::Measured,
    /// The height the Output panel's rows are stretched to, as laid out last frame ([`output_tracks`]).
    output_height: Rc<Cell<f32>>,
    _subscriptions: Vec<Subscription>,
}

/// The Output panel's `Grid` of four `Auto` rows (no spacing: the heading with its 10px bottom margin, Save to, the
/// custom folder row, hidden unless chosen, and the two switches with a 10px top margin) sits in the left column's `*`
/// row, so it is stretched to what the Thumbnails panel leaves, a few device pixels more than its rows, and Avalonia's
/// `Grid` hands those out a device pixel per row ([`sharex_ui::layout_round::grid_tracks`]), the hidden row too: at 125%
/// all four rows get one, so Save to starts 38 device pixels under the panel's padding and the switches 3 lower than
/// their content alone puts them; at 100% the first two rows get the two there are (#1436). `available` is the stretched
/// height in logical pixels, once measured. Returns the four rows' heights.
fn output_tracks(available: Option<f32>, custom: bool, scale: f32) -> [f32; 4] {
    use sharex_ui::layout_round::{grid_tracks, round, round_up};
    let margin = round(10.0, scale);
    // Each row's desired height: the content rounded up, plus its margin rounded on its own (`MeasureCore`).
    let heading = round_up(sharex_ui::form::text_block_line_exact(15.0), scale) + margin;
    let save = round_up(40.0, scale);
    let folder = if custom { round_up(40.0, scale) + margin } else { 0.0 };
    // The switches' own `Grid` (two rows of a 32px switch, 8 apart), rounded up as a whole.
    let switches = round_up(2.0 * round_up(32.0, scale) + 8.0, scale) + margin;
    let sizes = [heading, save, folder, switches];
    match available {
        Some(height) => grid_tracks(&sizes, height, scale).try_into().unwrap_or(sizes),
        None => sizes,
    }
}

/// The contact sheet panel's `Grid` of eight `Auto` rows (`RowSpacing="10"`) sits in the panel's `*` row, so it is
/// stretched to the panel's height, and Avalonia's `Grid` then hands the extra height to its rows a device pixel each
/// ([`sharex_ui::layout_round::grid_tracks`]): each row is a device pixel taller than its content at every scale, the
/// number boxes stretch with it (41 high at 100%, 51 at 125%) and the rows are 51, 64/63 and 76 device pixels apart
/// (#1436). `available` is the stretched height in logical pixels, once known. Returns each row's height and the gap
/// before rows 1 to 7.
fn sheet_rows(available: Option<f32>, scale: f32) -> (Vec<f32>, Vec<f32>) {
    use sharex_ui::layout_round::{grid_tracks, round_up, stack};
    let (number, switch) = (round_up(40.0, scale), round_up(32.0, scale));
    let sizes = [number, number, number, switch, switch, switch, switch, switch];
    let tracks = match available {
        Some(height) => grid_tracks(&sizes, height - 7.0 * 10.0, scale),
        None => sizes.to_vec(),
    };
    let (gaps, _) = stack(&tracks, 10.0, scale);
    (tracks, gaps)
}

impl VideoThumbnailerWindow {
    fn new(task: TaskSettings, ffmpeg: PathBuf, options: VideoThumbnailOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let numbers: Vec<Entity<InputState>> = Number::ALL
            .iter()
            .map(|n| {
                let value = n.clamp(n.get(&options)).to_string();
                let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
                sharex_ui::text_undo::number_box(&state, cx);
                state
            })
            .collect();
        let suffix = cx.new(|cx| InputState::new(window, cx).default_value(options.filename_suffix.clone()));
        let custom_folder = cx.new(|cx| InputState::new(window, cx).default_value(options.custom_output_directory.clone()));
        let mut subscriptions: Vec<Subscription> = Number::ALL
            .iter()
            .zip(&numbers)
            .map(|(n, input)| {
                let n = *n;
                cx.subscribe_in(input, window, move |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(n, state, e, window, cx))
            })
            .collect();
        subscriptions.push(cx.subscribe_in(&suffix, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                let value = state.read(cx).value().to_string();
                this.update(cx, |o| o.filename_suffix = value);
            }
        }));
        subscriptions.push(cx.subscribe_in(&custom_folder, window, |this: &mut Self, state, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                let value = state.read(cx).value().to_string();
                this.update(cx, |o| o.custom_output_directory = value);
            }
        }));
        Self {
            task,
            ffmpeg,
            options,
            numbers,
            suffix,
            custom_folder,
            open_combo: None,
            busy: false,
            progress: (0, 1),
            error: String::new(),
            focus: sharex_ui::focus::initial_focus(window, cx),
            sheet_height: Rc::default(),
            thumbnail_rows: Default::default(),
            output_height: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    /// The view model's `On*Changed`: the options are written back as they change.
    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut VideoThumbnailOptions)) {
        f(&mut self.options);
        save_options(&self.task, &self.options, cx);
        cx.notify();
    }

    fn video_path(&self) -> Option<PathBuf> {
        (!self.options.last_video_path.trim().is_empty()).then(|| PathBuf::from(&self.options.last_video_path))
    }

    /// `CanStart`.
    fn can_start(&self) -> bool {
        self.video_path().is_some_and(|p| p.is_file()) && self.ffmpeg.is_file() && !self.busy
    }

    /// `VideoPath` set: the error goes.
    fn set_video(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error.clear();
        self.update(cx, |o| o.last_video_path = path.to_string_lossy().into_owned());
    }

    /// `SelectVideoAsync`.
    fn browse_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::video_thumbnailer_types()).title(tr(t::VideoThumbnailerWindow_Select_video_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.set_video(path, cx));
            }
        })
        .detach();
    }

    /// `SelectOutputFolderAsync`.
    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().start_folder_opt(sharex_ui::open_dialog::existing_folder(&self.options.custom_output_directory)).title(tr(t::VideoThumbnailerWindow_Select_output_folder_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| {
                    let text = path.to_string_lossy().into_owned();
                    this.custom_folder.set_text(text.clone(), window, cx);
                    this.update(cx, |o| o.custom_output_directory = text);
                });
            }
        })
        .detach();
    }

    /// `StartAsync`: the frames off the UI thread, the progress as they come; the thumbnails then go to the task when
    /// Upload is on (`UploadManager.UploadFile`), else an error says there were none.
    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(video) = self.video_path().filter(|_| self.can_start()) else { return };
        self.busy = true;
        self.error.clear();
        self.progress = (0, self.options.thumbnail_count.max(1) as u32);
        self.open_combo = None;
        cx.notify();
        let options = tool_options(&self.options);
        let open_directory = self.options.open_directory;
        let upload = self.options.upload_thumbnails;
        let task = self.task.clone();
        let ffmpeg = self.ffmpeg.clone();
        let (tx, rx) = async_channel::unbounded::<(u32, u32)>();
        let (summary, video_details, audio_details) = (tr(h::VideoInfo_Summary).to_owned(), tr(h::VideoInfo_Video_details).to_owned(), tr(h::VideoInfo_Audio_details).to_owned());
        let work = sharex_ui::large_stack::spawn_fallible("video-thumbnailer", move || {
            thumbs::take_thumbnails(&ffmpeg, &video, &options, |info| info.summary(&summary, &video_details, &audio_details), |done, total| {
                let _ = tx.try_send((done, total));
            })
        });
        cx.spawn(async move |this, cx| {
            while let Ok(progress) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.progress = progress;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            // The folder opens and the thumbnails upload even when the window was closed meanwhile, as C#'s
            // thumbnailer and task callback do.
            if let Ok(Some(list)) = &result
                && !list.is_empty()
            {
                // `OpenDirectory`: the folder with the first image selected.
                if open_directory {
                    sharex_core::shell::show_in_explorer(&list[0].path);
                }
                if upload {
                    let paths: Vec<PathBuf> = list.iter().map(|t| t.path.clone()).collect();
                    cx.update(|cx| {
                        for path in paths {
                            crate::upload_jobs::upload_file(path, task.clone(), cx);
                        }
                    });
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(list)) if !list.is_empty() => {}
                    Ok(_) => this.error = tr(t::VideoThumbnailerViewModel_No_thumbnails).to_owned(),
                    Err(e) => {
                        log::warn!("creating video thumbnails failed: {e:#}");
                        this.error = e.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn number_event(&mut self, number: Number, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = number.parse(&state.read(cx).value())
                    && v != number.get(&self.options)
                {
                    self.update(cx, |o| number.set(o, v));
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = number.clamp(number.get(&self.options)).to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    fn step(&mut self, number: Number, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let value = number.clamp(number.get(&self.options).saturating_add(if up { 1 } else { -1 }));
        let index = Number::ALL.iter().position(|n| *n == number).unwrap_or(0);
        self.numbers[index].set_text(value.to_string(), window, cx);
        self.update(cx, |o| number.set(o, value));
    }

    fn numeric(&self, number: Number, enabled: bool, height: f32, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = number.id();
        let index = Number::ALL.iter().position(|n| *n == number).unwrap_or(0);
        let state = self.numbers[index].clone();
        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step(number, up, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max), value) = (number.range(), number.get(&self.options));
        let (can_up, can_down) = (enabled && value < max, enabled && value > min);
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(height))
            .pr(px(0.0))
            .when(!enabled, |d| d.opacity(0.5))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mr(px(8.0))
                    .relative()
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0().disabled(!enabled), number.label()).text_center(), &state))
                    // The maximum width's placeholder, centred over the text as the centred `TextBox` draws it. Avalonia
                    // centres a line only while it fits, so in a box narrower than the text (the 760px minimum window)
                    // it starts at the left and is cut at the right (#1136): auto margins, which never go below zero.
                    .children(if number == Number::MaxWidth { fields::watermark_centred(&state, tr(t::VideoThumbnailerWindow_0_keeps_original_size), cx) } else { None }),
            )
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(true)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(false))),
            )
            .into_any_element()
    }

    fn text_input(&self, state: &Entity<InputState>, name: &'static str, placeholder: Option<&'static str>, p: &Palette, cx: &App) -> gpui::AnyElement {
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .relative()
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), name), state)))
            .children(placeholder.and_then(|text| fields::watermark(state, text, 8.0, cx)))
            .into_any_element()
    }

    fn combo(&self, which: OpenCombo, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (id, list_id, label, names, selected): (&'static str, &'static str, &'static str, Vec<SharedString>, usize) = match which {
            OpenCombo::Format => ("vt-format", "vt-format-list", tr(t::VideoThumbnailerWindow_Image_format), ImageFormat::ALL.iter().map(|f| SharedString::from(format_name(*f))).collect(), self.options.image_format.index()),
            OpenCombo::Output => ("vt-output", "vt-output-list", tr(t::VideoThumbnailerWindow_Save_to), OUTPUTS.iter().map(|l| SharedString::from(output_name(*l))).collect(), self.options.output_location.index()),
        };
        let open = self.open_combo == Some(which);
        let select = Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, _, cx| {
            this.open_combo = None;
            match which {
                OpenCombo::Format => {
                    if let Some(f) = ImageFormat::ALL.get(index) {
                        let f = *f;
                        this.update(cx, |o| o.image_format = f);
                    }
                }
                OpenCombo::Output => {
                    if let Some(l) = OUTPUTS.get(index) {
                        let l = *l;
                        this.update(cx, |o| o.output_location = l);
                    }
                }
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            this.open_combo = open.then_some(which);
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        // `ComboBox` with its default `HorizontalAlignment="Left"`: as wide as its content; the item template's
        // `TextBlock` is Normal.
        let trigger = sharex_ui::a11y::name(fields::combo(id, names.get(selected).cloned(), "", true, p), label)
            .font_weight(FontWeight::NORMAL)
            .on_click(cx.listener(move |this, e, _, cx| {
                if sharex_ui::dismiss::just_closed(id, e) {
                    return;
                }
                this.open_combo = if this.open_combo == Some(which) { None } else { Some(which) };
                cx.notify();
            }));
        let mut el = div().relative().flex_none().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if open {
            // The reference's `ItemTemplate`s set `FontWeight="Normal"`, as the box does.
            let list = combo_list_weighted(list_id, names, selected, 80.0, nav.read(cx).list(), FontWeight::NORMAL, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    fn switch(&self, id: &'static str, label: &'static str, on: bool, enabled: bool, set: fn(&mut VideoThumbnailOptions, bool), p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let view = cx.entity().downgrade();
        switch_row(id, label, on, enabled, p, move |_, _, cx| {
            let _ = view.update(cx, |this, cx| this.update(cx, |o| set(o, !on)));
        })
        .min_h(px(30.0))
        .into_any_element()
    }
}

pub(crate) fn row_label(text: &'static str, width: f32, p: &Palette) -> gpui::Div {
    div().w(px(width)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

impl Render for VideoThumbnailerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.busy;
        let o = self.options.clone();
        // `Text="{Binding VideoPath, TargetNullValue='No video selected'}"`: the path is never null (an empty string
        // when there is none), so the C# window shows the stored path as it is and nothing for none (#1436).
        let path_text = self.options.last_video_path.clone();
        let video_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(section_heading(tr(t::VideoThumbnailerWindow_Video), &p).flex_none())
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(path_text))
            .child(text_button("vt-browse-video", tr(t::VideoThumbnailerWindow_Browse), idle, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse_video(w, cx)))));

        let scale = window.scale_factor();
        let box_height = sharex_ui::layout_round::round_up(40.0, scale);
        let row = |label: &'static str, width: f32, control: gpui::AnyElement| div().flex().items_center().gap(px(10.0)).child(row_label(label, width, &p)).child(control);
        // `Grid RowDefinitions="Auto,..." RowSpacing="10"` at its desired height: the gaps Avalonia leaves, so at 125%
        // the rows end 3 device pixels lower than flex gaps of 12.5 put them (#1436).
        let thumbnail_rows = vec![
            section_heading(tr(t::VideoThumbnailerWindow_Thumbnails), &p).into_any_element(),
            row(Number::Count.label(), 125.0, self.numeric(Number::Count, true, box_height, &p, cx)).into_any_element(),
            row(tr(t::VideoThumbnailerWindow_Image_format), 125.0, self.combo(OpenCombo::Format, &p, window, cx)).into_any_element(),
            row(Number::MaxWidth.label(), 125.0, self.numeric(Number::MaxWidth, true, box_height, &p, cx)).into_any_element(),
            row(tr(t::VideoThumbnailerWindow_Filename_suffix), 125.0, self.text_input(&self.suffix, tr(t::VideoThumbnailerWindow_Filename_suffix), None, &p, cx)).into_any_element(),
            self.switch("vt-random", tr(t::VideoThumbnailerWindow_Choose_a_random_frame_for_each_thumbnail), o.random_frame, true, |o, v| o.random_frame = v, &p, cx),
        ];
        let thumbnails = tool_panel(&p).flex().flex_col().children(self.thumbnail_rows.column(thumbnail_rows, 10.0, false, scale));

        let custom = o.output_location == ThumbnailLocationType::CustomFolder;
        // The four rows in the panel's stretched `*` row ([`output_tracks`]); the area's height is measured. Each row's
        // content keeps to the top of its row, as the C# combo and switches do; the extra pixel is below it.
        let measured = self.output_height.get();
        let tracks = output_tracks((measured > 0.0).then_some(measured), custom, scale);
        let margin = sharex_ui::layout_round::round(10.0, scale);
        let center = sharex_ui::layout_round::center;
        let switch_tracks = sharex_ui::layout_round::grid_tracks(&[sharex_ui::layout_round::round_up(32.0, scale); 2], tracks[3] - margin - 8.0, scale);
        let output_height = self.output_height.clone();
        let output = tool_panel(&p).flex_1().flex().flex_col().child(
            div()
                .flex_1()
                .relative()
                .flex()
                .flex_col()
                // The heading and the Save to label are centred (`VerticalAlignment="Center"`) in what their row leaves
                // them, as Avalonia rounds it: a pixel lower in a row the `Grid` made a pixel taller, at some scales.
                .child({
                    let line = sharex_ui::size_to_content::text_block_line(15.0, theme.line_height);
                    div().h(px(tracks[0])).flex_none().child(section_heading(tr(t::VideoThumbnailerWindow_Output), &p).mt(px(center(tracks[0] - margin, line, scale))).line_height(px(line)))
                })
                .child({
                    let line = sharex_ui::size_to_content::text_block_line(13.0, theme.line_height);
                    div()
                        .h(px(tracks[1]))
                        .flex_none()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(row_label(tr(t::VideoThumbnailerWindow_Save_to), 125.0, &p).mt(px(center(tracks[1], line, scale))).line_height(px(line)))
                        .child(self.combo(OpenCombo::Output, &p, window, cx))
                })
                .child(div().h(px(tracks[2])).flex_none().when(custom, |d| {
                    d.pt(px(margin)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.text_input(&self.custom_folder, tr(t::VideoThumbnailerWindow_Choose_an_output_folder), Some(tr(t::VideoThumbnailerWindow_Choose_an_output_folder)), &p, cx))
                            .child(text_button("vt-browse-folder", tr(t::VideoThumbnailerWindow_Browse), idle, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse_folder(w, cx))))),
                    )
                }))
                .child(
                    div()
                        .h(px(tracks[3]))
                        .flex_none()
                        .pt(px(margin))
                        .flex()
                        .flex_col()
                        .child(div().h(px(switch_tracks[0])).flex_none().child(self.switch("vt-upload", tr(t::VideoThumbnailerWindow_Upload_created_thumbnails), o.upload_thumbnails, true, |o, v| o.upload_thumbnails = v, &p, cx)))
                        .child(div().h(px(switch_tracks[1])).mt(px(8.0)).flex_none().child(self.switch("vt-open-folder", tr(t::VideoThumbnailerWindow_Open_output_folder_when_finished), o.open_directory, true, |o, v| o.open_directory = v, &p, cx))),
                )
                .child(
                    gpui::canvas(
                        move |bounds, window, _| {
                            let height = f32::from(bounds.size.height);
                            if (output_height.get() - height).abs() > 1e-3 {
                                output_height.set(height);
                                window.on_next_frame(|window, _| window.refresh());
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
        );

        let combined = o.combine_screenshots && idle;
        let combined_header = {
            let view = cx.entity().downgrade();
            let on = o.combine_screenshots;
            div().flex().items_center().min_h(px(30.0)).child(section_heading(tr(t::VideoThumbnailerWindow_Combined_contact_sheet), &p).flex_1()).child(sharex_ui::form::switch(
                "vt-combine",
                tr(t::VideoThumbnailerWindow_Combined_contact_sheet),
                on,
                idle,
                &p,
                move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.update(cx, |o| o.combine_screenshots = !on));
                },
            ))
        };
        let sheet = tool_panel(&p)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(combined_header)
            .child({
                // The eight rows in the panel's stretched `*` row ([`sheet_rows`]); the area's height is measured.
                let measured = self.sheet_height.get();
                let (tracks, gaps) = sheet_rows((measured > 0.0).then_some(measured), scale);
                let cell = self.sheet_height.clone();
                let rows: [gpui::AnyElement; 8] = [
                    row(Number::Columns.label(), 150.0, self.numeric(Number::Columns, combined, tracks[0], &p, cx)).into_any_element(),
                    row(Number::Padding.label(), 150.0, self.numeric(Number::Padding, combined, tracks[1], &p, cx)).into_any_element(),
                    row(Number::Spacing.label(), 150.0, self.numeric(Number::Spacing, combined, tracks[2], &p, cx)).into_any_element(),
                    self.switch("vt-video-info", tr(t::VideoThumbnailerWindow_Add_video_information), o.add_video_info, combined, |o, v| o.add_video_info = v, &p, cx),
                    self.switch("vt-timestamps", tr(t::VideoThumbnailerWindow_Show_timestamps), o.add_timestamp, combined, |o, v| o.add_timestamp = v, &p, cx),
                    self.switch("vt-shadows", tr(t::VideoThumbnailerWindow_Draw_thumbnail_shadows), o.draw_shadow, combined, |o, v| o.draw_shadow = v, &p, cx),
                    self.switch("vt-borders", tr(t::VideoThumbnailerWindow_Draw_thumbnail_borders), o.draw_border, combined, |o, v| o.draw_border = v, &p, cx),
                    self.switch("vt-keep", tr(t::VideoThumbnailerWindow_Keep_individual_screenshots), o.keep_screenshots, combined, |o, v| o.keep_screenshots = v, &p, cx),
                ];
                div()
                    .flex_1()
                    .relative()
                    .flex()
                    .flex_col()
                    .children(rows.into_iter().enumerate().map(|(i, r)| {
                        div().h(px(tracks[i])).when(i > 0, |d| d.mt(px(gaps[i - 1]))).flex().flex_col().justify_center().child(r)
                    }))
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                let height = f32::from(bounds.size.height);
                                if (cell.get() - height).abs() > 1e-3 {
                                    cell.set(height);
                                    window.on_next_frame(|window, _| window.refresh());
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
            });

        let can_start = self.can_start();
        let start = action_button("vt-start", i::IMAGES, tr(t::VideoThumbnailerWindow_Create_thumbnails), can_start, &theme).when(can_start, |d| d.on_click(cx.listener(|this, _, _, cx| this.start(cx))));
        let track = p.list_medium();
        let fraction = self.progress.0 as f32 / self.progress.1.max(1) as f32;
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            // The progress row keeps its 8px spacing while the bar is hidden, as the C# grid does.
            .child(if self.busy {
                div().h(px(5.0)).rounded(px(2.5)).bg(hsla(track)).overflow_hidden().child(div().h_full().w(gpui::relative(fraction)).bg(sharex_ui::accent_gradient(&p)))
            } else {
                div().h(px(0.0))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().when(!self.error.trim().is_empty(), |d| d.font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(self.error.clone()))))
                    .child(start),
            );

        div()
            .id("video-thumbnailer")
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
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(file) = paths.paths().first().cloned() {
                    this.set_video(file, cx);
                }
            }))
            .child(
                div()
                    .size_full()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(video_panel)
                    // `ColumnDefinitions="*,*"`: two equal columns whatever their content.
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap(px(12.0))
                            .child(div().flex_1().flex_basis(px(0.0)).min_w_0().flex().flex_col().gap(px(12.0)).child(thumbnails).child(output))
                            // The panel's padding and border inside the column, so both columns start from the same basis.
                            .child(div().flex_1().flex_basis(px(0.0)).min_w_0().flex().flex_col().child(sheet.w_full())),
                    )
                    .child(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contact_sheet_rows_take_a_device_pixel_each_from_the_stretched_grid() {
        // Device pixels from each row's top to the next, and each row's height.
        let device = |scale: f32| {
            let (tracks, gaps) = sheet_rows(Some(400.0), scale);
            let heights: Vec<f32> = tracks.iter().map(|t| (t * scale).round()).collect();
            let pitches: Vec<f32> = (0..7).map(|i| ((tracks[i] + gaps[i]) * scale).round()).collect();
            (heights, pitches)
        };
        // Measured on the reference (#1436): the number boxes are 41 high at 100% and 51 at 125%, 51 and 64, 63 apart;
        // the switch rows are 43 apart at 100% and 54, 54, 53 at 125%.
        let (heights, pitches) = device(1.0);
        assert_eq!(heights, [41.0, 41.0, 41.0, 33.0, 33.0, 33.0, 33.0, 33.0]);
        assert_eq!(pitches, [51.0, 51.0, 51.0, 43.0, 43.0, 43.0, 43.0]);
        let (heights, pitches) = device(1.25);
        assert_eq!(heights[0], 51.0);
        assert_eq!(pitches, [64.0, 63.0, 63.0, 54.0, 54.0, 53.0, 53.0]);
        // Until the area is measured, the rows keep their content's height.
        assert_eq!(sheet_rows(None, 1.0).0[0], 40.0);
    }

    #[test]
    fn the_output_rows_take_the_stretched_grids_spare_pixels_in_order() {
        let device = |tracks: [f32; 4], scale: f32| tracks.map(|t| (t * scale).round());
        // The rows' own heights at 125%: the 15px heading's line (25 in Segoe UI) plus its 12 margin, the 50 combo, the
        // hidden row, and the switches' 40 + 10 + 40 plus their 12 margin.
        let content = device(output_tracks(None, false, 1.25), 1.25);
        let heading = content[0];
        assert_eq!(content[1..], [50.0, 0.0, 102.0]);
        // Stretched by three device pixels, the first three rows get one each, the hidden one too; with more, all four
        // (as measured on the reference: Save to 38 below the panel's padding, the switches 3 lower than without).
        let sum: f32 = content.iter().sum();
        assert_eq!(device(output_tracks(Some((sum + 3.0) / 1.25), false, 1.25), 1.25), [heading + 1.0, 51.0, 1.0, 102.0]);
        assert_eq!(device(output_tracks(Some((sum + 9.0) / 1.25), false, 1.25), 1.25), [heading + 1.0, 51.0, 1.0, 103.0]);
        // At 100% with two to spare, the heading's and Save to's rows.
        let content = device(output_tracks(None, false, 1.0), 1.0);
        let sum: f32 = content.iter().sum();
        assert_eq!(device(output_tracks(Some(sum + 2.0), false, 1.0), 1.0), [content[0] + 1.0, 41.0, 0.0, content[3]]);
        // The custom folder row: its 10px margin and the 40px box.
        assert_eq!(device(output_tracks(None, true, 1.5), 1.5)[2], 15.0 + 60.0);
    }

    #[test]
    fn numbers_keep_their_ranges() {
        assert_eq!(Number::Count.parse("0"), Some(1));
        assert_eq!(Number::Count.parse("250"), Some(100));
        assert_eq!(Number::MaxWidth.parse("0"), Some(0));
        assert_eq!(Number::Columns.parse("3.6"), Some(4));
        assert_eq!(Number::Spacing.parse("x"), None);
    }

    #[test]
    fn options_map_to_the_tool() {
        let mut o = VideoThumbnailOptions::default();
        o.image_format = ImageFormat::JPEG;
        o.output_location = ThumbnailLocationType::CustomFolder;
        o.custom_output_directory = "C:/out".into();
        let t = tool_options(&o);
        assert_eq!((t.extension.as_str(), t.location, t.count, t.columns, t.max_thumbnail_width), ("jpg", Location::CustomFolder, 9, 3, 512));
        assert_eq!(t.custom_folder, PathBuf::from("C:/out"));
        assert!(t.combine && t.add_timestamp && t.draw_border && !t.keep_screenshots);
    }
}
