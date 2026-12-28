//! The Before upload window (`ShareX/Presentation/BeforeUpload/BeforeUploadWindow.axaml`), which `WorkerTask.DoUploadJob`
//! opens right before a task uploads when the After capture task "Show before upload window" is on
//! (`BeforeUploadWindowIntegration.Show`).
//!
//! A heading band with the upload tile, "Before upload" and the prompt ("{0} is about to be uploaded to {1}. You may
//! choose a different destination."); below it, on the left, a card with the destinations that are set up for the
//! task's data (`CreateDestinationOptions`) as radio buttons, the task's own one checked; on the right the preview,
//! which opens the image viewer on a left press and has "Copy preview image" on a right click over the image, with the
//! image's size in a badge; or, for data without an image, a file icon and the file name. Upload (Enter) uploads to the
//! checked destination, Cancel (Escape) or the close button leaves the task without an upload.
//!
//! Picking a destination changes this task's settings only (`Info.TaskSettings`, the task's own copy), and the prompt
//! follows it. A destination the user picked here is also this upload's explicit destination, so it wins over the
//! destination routes (which the reference doesn't have); the one the task already had leaves them in charge. The
//! window is 900 by 560 (at least 720 by 460), resizable, on top and centred on the screen.

use crate::tool_style::panel_card;
use sharex_ui::fonts::TextFont as _;
use crate::image_preview::{image_preview, PreviewImage};
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::destinations::{DestinationList, FILE_DESTINATIONS, IMAGE_DESTINATIONS, TEXT_DESTINATIONS, URL_SHORTENERS};
use sharex_core::files::file_name_extension;
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::controls::ButtonContent;
use sharex_ui::flyout::FlyoutMenu;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{hsla, icon, Theme};
use sharex_uploaders::{
    resolve_upload_route_for_task, DataKind, FileTypeRef, FileTypeRouteTable, PremadeFileType, RouteOutcome, RouteSource, RouteTarget, UploaderService,
    UploadersConfig,
};
use std::sync::Arc;

/// `Width="900" Height="560" MinWidth="720" MinHeight="460"`.
const WINDOW_SIZE: (f32, f32) = (900.0, 560.0);
const MIN_SIZE: (f32, f32) = (720.0, 460.0);
/// The destination column (`ColumnDefinitions="360,*"`).
const LEFT_WIDTH: f32 = 360.0;
/// A 13px `TextBlock` line, which Avalonia rounds up from 17.3 to whole pixels.
const LINE: f32 = 18.0;

/// What the task uploads (`EDataType`), which decides the destinations offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    Image,
    Text,
    File,
    Url,
}

/// The destination list a value belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    Image,
    Text,
    File,
    UrlShortener,
}

impl List {
    fn destinations(self) -> &'static DestinationList {
        match self {
            List::Image => &IMAGE_DESTINATIONS,
            List::Text => &TEXT_DESTINATIONS,
            List::File => &FILE_DESTINATIONS,
            List::UrlShortener => &URL_SHORTENERS,
        }
    }
}

/// An entry of the destination list (`BeforeUploadDestinationOption`): a configured "My destinations" instance, a
/// destination of the data's own kind, or a file destination that an image or text goes to through "File uploader".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationOption {
    pub label: String,
    data: DataType,
    list: List,
    name: &'static str,
    /// A configured "My destinations" instance target; built-in host fields are unused then.
    instance: Option<RouteTarget>,
    /// Keeps an unlisted normal route (such as a built-in extension override or broken route) without overriding it.
    preserve_route: bool,
}

impl DestinationOption {
    /// What selecting it writes to the task settings (the `select` action of `CreateOption`).
    pub fn select(&self, task: &mut TaskSettings) {
        if self.preserve_route || self.instance.is_some() {
            return;
        }
        let name = self.name.to_string();
        match (self.data, self.list) {
            (DataType::Image, List::Image) => task.image_destination = name,
            (DataType::Image, _) => {
                task.image_destination = "FileUploader".into();
                task.image_file_destination = name;
            }
            (DataType::Text, List::Text) => task.text_destination = name,
            (DataType::Text, _) => {
                task.text_destination = "FileUploader".into();
                task.text_file_destination = name;
            }
            (DataType::File, _) => {
                task.image_destination = "FileUploader".into();
                task.text_destination = "FileUploader".into();
                task.image_file_destination = name.clone();
                task.text_file_destination = name.clone();
                task.file_destination = name;
            }
            (DataType::Url, _) => task.url_shortener_destination = name,
        }
    }

    /// The destination it stands for as an explicit choice for this upload: a "My destinations" instance, a built-in
    /// uploader, or the custom uploader the label names. A preserved normal route or a URL shortener returns `None`.
    pub fn route_target(&self, task: &TaskSettings, config: &UploadersConfig) -> Option<RouteTarget> {
        if self.preserve_route {
            return None;
        }
        if let Some(target) = &self.instance {
            return Some(target.clone());
        }
        if is_custom(self.name) {
            let index = custom_index(self.list, task, config)?;
            let item = config.custom_uploaders_list.get(index)?;
            return Some(RouteTarget::CustomUploader { name: item.display_name(), index, destination_type: item.destination_type });
        }
        let service = match self.list {
            List::Image => UploaderService::Image(self.name),
            List::Text => UploaderService::Text(self.name),
            List::File => UploaderService::File(self.name),
            List::UrlShortener => return None,
        };
        Some(RouteTarget::BuiltIn(service))
    }

    /// Whether an upload routed to `target` goes to it. An uploader filter names the custom uploader only by its kind.
    fn stands_for(&self, target: &RouteTarget, task: &TaskSettings, config: &UploadersConfig) -> bool {
        self.route_target(task, config).as_ref() == Some(target)
            || match (target, self.list) {
                (RouteTarget::BuiltIn(UploaderService::Image(name)), List::Image)
                | (RouteTarget::BuiltIn(UploaderService::Text(name)), List::Text)
                | (RouteTarget::BuiltIn(UploaderService::File(name)), List::File) => self.name == *name,
                _ => false,
            }
    }

    /// Whether the task uses it now (the `selected` of `CreateOption`).
    fn is_selected(&self, task: &TaskSettings) -> bool {
        if self.preserve_route || self.instance.is_some() {
            return false;
        }
        match (self.data, self.list) {
            (DataType::Image, List::Image) => task.image_destination == self.name,
            (DataType::Image, _) => task.image_destination == "FileUploader" && task.image_file_destination == self.name,
            (DataType::Text, List::Text) => task.text_destination == self.name,
            (DataType::Text, _) => task.text_destination == "FileUploader" && task.text_file_destination == self.name,
            (DataType::File, _) => task.file_destination == self.name,
            (DataType::Url, _) => task.url_shortener_destination == self.name,
        }
    }
}

/// The custom uploader a custom destination of `list` uses (`Custom*Selected`).
fn custom_selected(list: List, config: &UploadersConfig) -> i32 {
    match list {
        List::Image => config.custom_image_uploader_selected,
        List::Text => config.custom_text_uploader_selected,
        List::File => config.custom_file_uploader_selected,
        List::UrlShortener => config.custom_url_shortener_selected,
    }
}

fn is_custom(name: &str) -> bool {
    matches!(name, "CustomImageUploader" | "CustomTextUploader" | "CustomFileUploader" | "CustomURLShortener")
}

/// `UploadersConfigValidator.Validate` (each service's `CheckConfig`): a custom uploader needs a valid index, a URL
/// shortener what its service needs, and the other destinations what `validate_uploader_config` checks.
fn is_valid(list: List, name: &str, config: &UploadersConfig) -> bool {
    let not_empty = |s: &str| !s.is_empty();
    if is_custom(name) {
        return usize::try_from(custom_selected(list, config)).is_ok_and(|i| i < config.custom_uploaders_list.len());
    }
    match list {
        List::UrlShortener => match name {
            "BITLY" => config.bitly_oauth2_info.as_ref().is_some_and(|i| i.is_authorized()),
            "YOURLS" => not_empty(&config.yourls_api_url) && (not_empty(&config.yourls_signature) || (not_empty(&config.yourls_username) && not_empty(&config.yourls_password))),
            "Polr" => not_empty(&config.polr_api_hostname) && not_empty(&config.polr_api_key),
            "FirebaseDynamicLinks" => not_empty(&config.firebase_web_api_key) && not_empty(&config.firebase_dynamic_link_domain),
            "Kutt" => config.kutt_settings.api_key.as_deref().is_some_and(not_empty),
            _ => true,
        },
        _ => sharex_uploaders::instance_validate::validate_uploader_config(name, config).is_ok(),
    }
}

/// The custom uploader a custom destination uses (`GetDestinationLabel`): the selected one, or the task's own one when it
/// overrides it (`BetweenOrDefault`); none while nothing is selected or the index is out of the list.
fn custom_index(list: List, task: &TaskSettings, config: &UploadersConfig) -> Option<usize> {
    let count = config.custom_uploaders_list.len() as i32;
    let mut index = custom_selected(list, config);
    if index < 0 {
        return None;
    }
    if task.override_custom_uploader {
        let i = task.custom_uploader_index;
        index = if (0..count).contains(&i) { i } else { 0 };
    }
    usize::try_from(index).ok().filter(|i| *i < config.custom_uploaders_list.len())
}

/// `GetDestinationLabel`: "Custom \[name\]" for a custom destination with an uploader, else the destination's name.
fn label(list: List, name: &'static str, task: &TaskSettings, config: &UploadersConfig) -> String {
    let fallback = list.destinations().describe(name).to_string();
    if !is_custom(name) {
        return fallback;
    }
    match custom_index(list, task, config).and_then(|i| config.custom_uploaders_list.get(i)) {
        Some(item) => tr(m::BeforeUploadWindow_CustomUploader).replace("{0}", &item.display_name()),
        None => fallback,
    }
}

/// Lists compatible "My destinations" instances and preselects the actual normal route (keeping an unlisted or broken
/// normal route as a non-overriding leading choice); falls back to built-in destinations when no instance accepts the
/// data. `explicit` is a destination already chosen for this upload (in the After capture window), which stands in for the
/// normal route. URL shorteners have no instances.
pub fn destination_options(
    data: DataType,
    task: &TaskSettings,
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    file_name: &str,
    explicit: Option<&RouteTarget>,
) -> (Vec<DestinationOption>, Option<usize>) {
    let routed_kind = match data {
        DataType::Image => Some((FileTypeRef::Premade(PremadeFileType::Images), DataKind::Image)),
        DataType::Text => Some((FileTypeRef::Premade(PremadeFileType::Text), DataKind::Text)),
        DataType::File => {
            let file_type = if let Some((ct, _)) = routes.match_custom_file_type(file_name) {
                FileTypeRef::Custom(ct.id.clone())
            } else {
                FileTypeRef::Premade(PremadeFileType::from_extension(&file_name_extension(file_name)))
            };
            Some((file_type, DataKind::File))
        }
        DataType::Url => None,
    };
    let mut normal_route = None;
    if let Some((file_type, kind)) = routed_kind {
        let instances = routes.compatible_instances_for(&file_type);
        let route = resolve_upload_route_for_task(
            config,
            &crate::upload::destinations(task),
            routes,
            &task.route_overrides,
            &task.upload().uploader_filters,
            explicit,
            kind,
            file_name,
        );
        let normal_route = normal_route.insert(route);
        if !instances.is_empty() || matches!(explicit, Some(RouteTarget::Instance { .. })) {
            let routed = match &*normal_route {
                RouteOutcome::Resolved(resolution) => resolution.instance_id.as_deref(),
                RouteOutcome::BrokenRoute { .. } => None,
            };
            let selected = instances.iter().position(|i| routed == Some(i.id.as_str()));
            let mut options: Vec<_> = instances
                .into_iter()
                .map(|instance| DestinationOption {
                    label: instance.name.clone(),
                    data,
                    list: List::File,
                    name: "",
                    instance: Some(RouteTarget::Instance {
                        id: instance.id.clone(),
                        name: instance.name.clone(),
                        uploader: instance.uploader.clone(),
                    }),
                    preserve_route: false,
                })
                .collect();
            if selected.is_none() {
                // Keep the actual normal route, even if broken, so leaving it untouched preserves its outcome.
                options.insert(
                    0,
                    DestinationOption {
                        label: normal_route.host_name(),
                        data,
                        list: List::File,
                        name: "",
                        instance: None,
                        preserve_route: true,
                    },
                );
                return (options, Some(0));
            }
            return (options, selected);
        }
    }
    let lists: &[List] = match data {
        DataType::Image => &[List::Image, List::File],
        DataType::Text => &[List::Text, List::File],
        DataType::File => &[List::File],
        DataType::Url => &[List::UrlShortener],
    };
    let mut options = Vec::new();
    for list in lists {
        for name in list.destinations().names() {
            if name == "FileUploader" || !is_valid(*list, name, config) {
                continue;
            }
            options.push(DestinationOption {
                label: label(*list, name, task, config),
                data,
                list: *list,
                name,
                instance: None,
                preserve_route: false,
            });
        }
    }
    // A file type route, a task override or an uploader filter beats the task's own destination.
    if let Some(route) = normal_route.filter(|route| !uses_default_destination(route)) {
        if let RouteOutcome::Resolved(resolution) = &route
            && let Some(index) = options.iter().position(|o| o.stands_for(&resolution.target, task, config))
        {
            return (options, Some(index));
        }
        options.insert(
            0,
            DestinationOption { label: route.host_name(), data, list: List::File, name: "", instance: None, preserve_route: true },
        );
        return (options, Some(0));
    }
    let selected = options.iter().position(|o| o.is_selected(task));
    (options, selected)
}

/// Whether nothing but the task's own destination decides where the upload goes.
pub(crate) fn uses_default_destination(route: &RouteOutcome) -> bool {
    matches!(route, RouteOutcome::Resolved(resolution) if matches!(resolution.source, RouteSource::CategoryDefault(_)))
}

/// `UpdatePrompt`: "Please choose a destination." until one is checked.
pub fn prompt(file_name: &str, destination: Option<&str>) -> String {
    match destination {
        Some(d) if !d.is_empty() => tr(m::BeforeUploadWindow_UploadPrompt).replace("{0}", file_name).replace("{1}", d),
        _ => tr(m::BeforeUploadWindow_ChooseDestination).to_string(),
    }
}

/// What Upload answers: the task settings with the destination picked, and that destination as this upload's explicit
/// one when the user picked another than the task had.
pub struct Picked {
    pub task: TaskSettings,
    pub target: Option<RouteTarget>,
}

/// What the window shows of the task.
pub struct Info {
    pub data: DataType,
    /// `Info.FileName`.
    pub file_name: String,
    /// The captured image, or the task's image file loaded (`Info.Metadata.Image`, else `LoadImage(FilePath)`).
    pub image: Option<Arc<image::RgbaImage>>,
    /// The destination already chosen for this upload in the After capture window.
    pub explicit: Option<RouteTarget>,
}

/// `BeforeUploadWindowIntegration.Show`: opens the window for a task about to upload with `task`. The receiver gets
/// the pick when Upload is clicked, or `None` when the window closed otherwise (or could not open).
pub fn ask(info: Info, task: TaskSettings, cx: &mut App) -> async_channel::Receiver<Option<Picked>> {
    let (reply, answer) = async_channel::bounded(1);
    let bounds = sharex_ui::window_place::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
    let title = SharedString::from(tr(m::BeforeUploadWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let for_window = reply.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `Topmost="True"`, and `Activate()` when it opens.
        crate::platform::set_topmost(window, true);
        window.activate_window();
        let view = cx.new(|cx| BeforeUploadWindow::new(info, task, for_window, cx));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |v, _| v.reply(None));
            true
        });
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, _| {
        if let Err(e) = opened {
            // `completion.TrySetResult(false)`: no upload.
            log::error!("opening the Before upload window failed: {e:#}");
            let _ = reply.try_send(None);
        }
    });
    answer
}

pub struct BeforeUploadWindow {
    task: TaskSettings,
    file_name: String,
    options: Vec<DestinationOption>,
    selected: Option<usize>,
    /// The destination the task had when the window opened.
    initial: Option<usize>,
    preview: Option<PreviewImage>,
    /// Until the window is answered.
    reply: Option<async_channel::Sender<Option<Picked>>>,
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl BeforeUploadWindow {
    fn new(info: Info, task: TaskSettings, reply: async_channel::Sender<Option<Picked>>, cx: &mut Context<Self>) -> Self {
        // Gone without an answer (ShareX quits): no upload.
        cx.on_release(|v: &mut Self, _| v.reply(None)).detach();
        let state = AppState::get(cx);
        let routes = state.routes.snapshot();
        let (options, selected) = destination_options(info.data, &task, &state.uploaders, &routes, &info.file_name, info.explicit.as_ref());
        let preview = info.image.map(PreviewImage::new);
        Self {
            task,
            file_name: info.file_name,
            options,
            selected,
            initial: selected,
            preview,
            reply: Some(reply),
            menu: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    /// Hands the answer to the task that waits, once.
    fn reply(&mut self, picked: Option<Picked>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(picked);
        }
    }

    /// `OnUploadClick`: `Accepted = true`.
    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = picked_target(self.selected, self.initial, &self.options, &self.task, &AppState::get(cx).uploaders);
        let task = self.task.clone();
        self.reply(Some(Picked { task, target }));
        window.remove_window();
    }

    fn cancel(&mut self, window: &mut Window) {
        self.reply(None);
        window.remove_window();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(option) = self.options.get(index) {
            option.select(&mut self.task);
            self.selected = Some(index);
            cx.notify();
        }
    }

    /// `Image.ContextMenu`: Copy preview image.
    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let menu = crate::image_preview::preview_menu("before-upload-preview-menu", tr(m::BeforeUploadWindow_CopyPreviewImage), cx.entity().downgrade(), |v| v.preview.as_ref(), |v| v.menu = None, cx);
        self.menu = Some((position, menu));
        cx.notify();
    }

    fn header(&self, p: &Palette) -> impl IntoElement {
        let destination = self.selected.and_then(|i| self.options.get(i)).map(|o| o.label.as_str());
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                crate::tool_style::header_icon_tile(i::UPLOAD, p),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    // Avalonia rounds each line up to whole pixels: 25.3 to 26 and 17.3 to 18.
                    .child(div().text_size(px(19.0)).line_height(px(26.0)).text_color(hsla(p.accent_text)).child(tr(m::BeforeUploadWindow_Heading)))
                    .child(div().line_height(px(LINE)).child(sharex_ui::line_text::wrapping(prompt(&self.file_name, destination)))),
            )
    }

    /// A `RadioButton.destination-option`: `Margin="2,0"`, `Padding="7,1"`, `FontWeight="Normal"`.
    fn destination(&self, index: usize, option: &DestinationOption, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = self.selected == Some(index);
        let entity = cx.entity().downgrade();
        sharex_ui::form::radio_button(
            ("before-upload-destination", index),
            option.label.clone(),
            sharex_ui::form::RadioContent::Text,
            div().text_size(px(15.0)).child(option.label.clone()),
            checked,
            p,
            move |_, cx| {
                let _ = entity.update(cx, |this, cx| this.select(index, cx));
            },
        )
        .mx(px(2.0))
        // `Padding="7,1"`: 7px from the circle.
        .gap(px(7.0))
        .font_weight(FontWeight::NORMAL)
    }

    /// The left card: the "Destination" band and the destinations.
    fn destinations_card(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let band = div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .rounded(px(6.0))
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_center()
            .child(div().line_height(px(LINE)).child(tr(m::BeforeUploadWindow_Destination)));
        let mut list = div().pl(px(4.0)).pr(px(4.0)).pt(px(2.0)).pb(px(8.0)).flex().flex_col();
        for (index, option) in self.options.iter().enumerate() {
            list = list.child(self.destination(index, option, p, cx));
        }
        // `ScrollViewer.VerticalScrollBarVisibility="Auto"`, no horizontal scrolling.
        let scroller = sharex_ui::focus::scroll_viewer(div(), &self.scroll).id("before-upload-destinations").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(list).vertical_scroll_bar(&self.scroll, cx);
        panel_card(p)
            .w(px(LEFT_WIDTH))
            .flex_none()
            .min_h_0()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(band)
            .child(div().flex_1().min_h_0().relative().child(scroller))
    }

    fn preview_panel(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let card = panel_card(p).id("before-upload-preview").flex_1().min_w_0().relative().overflow_hidden();
        let Some(preview) = &self.preview else {
            // `EmptyPreview`: the file icon and the file name, or "No preview available".
            let text = if self.file_name.is_empty() { tr(m::BeforeUploadWindow_NoPreview).to_string() } else { self.file_name.clone() };
            let mut faded = p.text;
            faded.a = (faded.a as f32 * 0.45).round() as u8;
            return card
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon(i::FILE_TEXT, 48.0, faded))
                        .child(div().max_w(px(320.0)).line_height(px(LINE)).text_center().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(text))),
                );
        };
        let entity = cx.entity().downgrade();
        card.child(image_preview("before-upload-image", preview, p).on_menu(move |position, _, cx| {
            let _ = entity.update(cx, |this, cx| this.open_menu(position, cx));
        }))
    }

    fn buttons(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        // `Button.compact`: MinWidth 96, Padding 14,5; ShareX's button style keeps it 40 high over `MinHeight="32"`.
        let compact = |id: &'static str, content: ButtonContent, label: &'static str| {
            sharex_ui::a11y::name(sharex_ui::dialog::button_for(id, content, true, p), label).min_w(px(96.0)).px(px(14.0)).py(px(5.0)).child(label).map(|d| sharex_ui::focus::tab_stop(d, true, p))
        };
        div()
            .flex_none()
            .flex()
            .justify_end()
            .gap(px(7.0))
            .child(compact("before-upload-upload", ButtonContent::Primary, tr(m::BeforeUploadWindow_Upload)).on_click(cx.listener(|this, _, window, cx| this.upload(window, cx))))
            .child(compact("before-upload-cancel", ButtonContent::Text, tr(m::BeforeUploadWindow_Cancel)).on_click(cx.listener(|this, _, window, _| this.cancel(window))))
    }
}

/// The explicit destination of an upload: the picked one, when it is not the one the task had.
fn picked_target(selected: Option<usize>, initial: Option<usize>, options: &[DestinationOption], task: &TaskSettings, config: &UploadersConfig) -> Option<RouteTarget> {
    let index = selected.filter(|i| Some(*i) != initial)?;
    options.get(index)?.route_target(task, config)
}

impl Render for BeforeUploadWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let menu = self.menu.clone();
        // Something in the window holds GPUI's focus, so Enter, Escape and Tab reach it once the window is activated.
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("before-upload")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // Upload's `IsDefault` and Cancel's `IsCancel`.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "enter" => this.upload(window, cx),
                    "escape" => {
                        if this.menu.take().is_some() {
                            cx.notify();
                        } else {
                            this.cancel(window);
                        }
                    }
                    _ => {}
                }
            }))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            // The window's `TextBlock`s: SemiBold in the secondary text color.
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(self.header(&p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pt(px(14.0))
                    .px(px(18.0))
                    .pb(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().flex_1().min_h_0().flex().gap(px(14.0)).child(self.destinations_card(&p, cx)).child(self.preview_panel(&p, cx)))
                    .child(self.buttons(&p, cx)),
            )
            // A `ContextMenu`: a press outside it closes it and goes on to what is under it.
            .when_some(menu, |d, (position, menu)| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(options: &[DestinationOption]) -> Vec<&'static str> {
        options.iter().map(|o| o.name).collect()
    }

    #[test]
    fn an_image_offers_its_destinations_then_the_file_ones() {
        let config = UploadersConfig::default();
        let routes = FileTypeRouteTable::default();
        let (options, _) = destination_options(DataType::Image, &TaskSettings::default(), &config, &routes, "shot.png", None);
        let names = names(&options);
        // Imgur needs nothing set up when anonymous; no custom uploader is set up, and "File uploader" is never listed.
        assert!(names.contains(&"Imgur"));
        assert!(!names.contains(&"FileUploader"));
        assert!(!names.contains(&"CustomImageUploader"));
        // The file destinations come after the image ones.
        let first_file = options.iter().position(|o| o.list == List::File).unwrap();
        assert!(options[..first_file].iter().all(|o| o.list == List::Image));
        assert!(names.contains(&"Uguu"));
    }

    #[test]
    fn a_url_offers_the_shorteners_that_are_set_up() {
        let mut config = UploadersConfig::default();
        let routes = FileTypeRouteTable::default();
        let (options_now, _) = destination_options(DataType::Url, &TaskSettings::default(), &config, &routes, "", None);
        let names_now = names(&options_now);
        assert!(names_now.contains(&"ISGD"));
        assert!(!names_now.contains(&"BITLY"), "bit.ly needs a sign-in");
        assert!(!names_now.contains(&"Polr"));
        config.polr_api_hostname = "polr.example".into();
        config.polr_api_key = "key".into();
        let (options_with_polr, _) = destination_options(DataType::Url, &TaskSettings::default(), &config, &routes, "", None);
        assert!(names(&options_with_polr).contains(&"Polr"));
    }

    #[test]
    fn selecting_writes_the_task_settings() {
        let config = UploadersConfig::default();
        let routes = FileTypeRouteTable::default();
        let mut task = TaskSettings::default();
        let (options, _) = destination_options(DataType::Image, &task, &config, &routes, "shot.png", None);
        let uguu = options.iter().find(|o| o.name == "Uguu").unwrap();
        uguu.select(&mut task);
        assert_eq!((task.image_destination.as_str(), task.image_file_destination.as_str()), ("FileUploader", "Uguu"));
        assert!(uguu.is_selected(&task));
        let imgur = options.iter().find(|o| o.name == "Imgur").unwrap();
        assert!(!imgur.is_selected(&task));
        imgur.select(&mut task);
        assert_eq!(task.image_destination, "Imgur");
        // A file goes to the file destination for every kind.
        let (file, _) = destination_options(DataType::File, &task, &config, &routes, "archive.zip", None);
        file.iter().find(|o| o.name == "Uguu").unwrap().select(&mut task);
        assert_eq!(
            (task.image_destination.as_str(), task.text_destination.as_str(), task.image_file_destination.as_str(), task.text_file_destination.as_str(), task.file_destination.as_str()),
            ("FileUploader", "FileUploader", "Uguu", "Uguu", "Uguu")
        );
        // A text keeps its own destination unless it goes through File uploader.
        let (text, _) = destination_options(DataType::Text, &task, &config, &routes, "note.txt", None);
        text.iter().find(|o| o.list == List::Text).unwrap().select(&mut task);
        assert_ne!(task.text_destination, "FileUploader");
    }

    #[test]
    fn only_a_changed_pick_overrides_the_routes() {
        let config = UploadersConfig::default();
        let routes = FileTypeRouteTable::default();
        let task = TaskSettings::default();
        let (options, _) = destination_options(DataType::Image, &task, &config, &routes, "shot.png", None);
        let imgur = options.iter().position(|o| o.name == "Imgur").unwrap();
        let uguu = options.iter().position(|o| o.name == "Uguu").unwrap();
        // Unchanged: the routes stay in charge.
        assert_eq!(picked_target(Some(imgur), Some(imgur), &options, &task, &config), None);
        // Another pick is this upload's explicit destination.
        assert_eq!(picked_target(Some(uguu), Some(imgur), &options, &task, &config), Some(RouteTarget::BuiltIn(UploaderService::File("Uguu"))));
        assert_eq!(picked_target(Some(imgur), None, &options, &task, &config), Some(RouteTarget::BuiltIn(UploaderService::Image("Imgur"))));
        // A URL shortener is not routed.
        let (urls, _) = destination_options(DataType::Url, &task, &config, &routes, "", None);
        assert_eq!(urls[0].route_target(&task, &config), None);
    }

    #[test]
    fn lists_compatible_my_destinations_and_preserves_routes_until_changed() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        for (id, name, uploader, accepts) in [
            ("s3", "My S3", "AmazonS3", vec![PremadeFileType::Images]),
            ("fish", "img.fish", "ImgFish", vec![PremadeFileType::Images]),
            ("docs", "Docs Only", "FTP", vec![PremadeFileType::Documents]),
        ] {
            table.instances.push(sharex_uploaders::DestinationInstance {
                id: id.into(),
                name: name.into(),
                uploader: uploader.into(),
                settings: Default::default(),
                accepts,
                secret_ref: None,
            });
        }
        table
            .set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), "s3")
            .unwrap();
        let mut task = TaskSettings::default();
        let (options, selected) = destination_options(DataType::Image, &task, &config, &table, "shot.png", None);
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["My S3", "img.fish"]);
        assert_eq!(selected, Some(0));

        // Unchanged selection returns None so configured routes stay in charge.
        assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
        // Selecting another instance yields RouteTarget::Instance without mutating task route overrides.
        options[1].select(&mut task);
        assert!(task.route_overrides.is_empty());
        assert_eq!(
            picked_target(Some(1), selected, &options, &task, &config),
            Some(RouteTarget::Instance {
                id: "fish".into(),
                name: "img.fish".into(),
                uploader: "ImgFish".into(),
            })
        );
    }

    #[test]
    fn a_destination_picked_after_the_capture_is_the_one_shown() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        for (id, uploader) in [("s3", "AmazonS3"), ("fish", "ImgFish")] {
            table.instances.push(sharex_uploaders::DestinationInstance {
                id: id.into(),
                name: id.into(),
                uploader: uploader.into(),
                settings: Default::default(),
                accepts: vec![PremadeFileType::Images],
                secret_ref: None,
            });
        }
        table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), "s3").unwrap();
        let task = TaskSettings::default();
        let fish = RouteTarget::Instance { id: "fish".into(), name: "fish".into(), uploader: "ImgFish".into() };
        let (options, selected) = destination_options(DataType::Image, &task, &config, &table, "shot.png", Some(&fish));
        assert_eq!(selected.map(|i| options[i].label.as_str()), Some("fish"));
        // Going back to the normal route counts as a pick, so it replaces the one from the After capture window.
        let s3 = options.iter().position(|o| o.label == "s3");
        assert!(matches!(picked_target(s3, selected, &options, &task, &config), Some(RouteTarget::Instance { id, .. }) if id == "s3"));
    }

    #[test]
    fn a_route_beats_the_tasks_destination_without_my_destinations() {
        let config = UploadersConfig::default();
        let task = TaskSettings { image_destination: "Imgur".into(), ..Default::default() };
        let route = |target: &str| FileTypeRouteTable {
            file_type_overrides: vec![sharex_uploaders::FileTypeRoute { extension: "png".into(), target: target.into() }],
            ..Default::default()
        };
        // A route to a listed destination selects it, and leaving it selected keeps the route.
        let (options, selected) = destination_options(DataType::Image, &task, &config, &route("Uguu"), "shot.png", None);
        assert_eq!(selected.map(|i| options[i].name), Some("Uguu"));
        assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
        // The task's own destination is another pick then.
        let imgur = options.iter().position(|o| o.name == "Imgur").unwrap();
        assert_eq!(picked_target(Some(imgur), selected, &options, &task, &config), Some(RouteTarget::BuiltIn(UploaderService::Image("Imgur"))));
        // A route to a destination that isn't set up, and so isn't listed, or that is gone: named first and kept.
        for target in ["Dropbox", "instance:missing"] {
            let (options, selected) = destination_options(DataType::Image, &task, &config, &route(target), "shot.png", None);
            assert_eq!(selected, Some(0));
            assert!(options[0].preserve_route);
            assert!(!options[1..].iter().any(|o| o.preserve_route));
        }
        // An uploader filter counts too, and a route for another file type does not.
        let mut filtered = task.clone();
        let uguu = sharex_core::settings::UploaderFilter { uploader: "Uguu".into(), extensions: vec!["png".into()], ..Default::default() };
        filtered.upload_settings = Some(sharex_core::settings::TaskSettingsUpload { uploader_filters: vec![uguu], ..Default::default() });
        let (options, selected) = destination_options(DataType::Image, &filtered, &config, &FileTypeRouteTable::default(), "shot.png", None);
        assert_eq!(selected.map(|i| options[i].name), Some("Uguu"));
        let (options, selected) = destination_options(DataType::Image, &task, &config, &route("Uguu"), "shot.jpg", None);
        assert_eq!(selected.map(|i| options[i].name), Some("Imgur"));
    }

    #[test]
    fn preserves_unlisted_builtin_and_broken_routes() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        table.instances.push(sharex_uploaders::DestinationInstance {
            id: "s3".into(),
            name: "My S3".into(),
            uploader: "AmazonS3".into(),
            settings: Default::default(),
            accepts: vec![PremadeFileType::Images],
            secret_ref: None,
        });
        for (target, broken) in [("Imgur", false), ("instance:missing", true)] {
            table.file_type_overrides = vec![sharex_uploaders::FileTypeRoute {
                extension: "png".into(),
                target: target.into(),
            }];
            let task = TaskSettings::default();
            let defaults = crate::upload::destinations(&task);
            let normal = resolve_upload_route_for_task(
                &config,
                &defaults,
                &table,
                &task.route_overrides,
                &task.upload().uploader_filters,
                None,
                DataKind::Image,
                "shot.png",
            );
            assert_eq!(matches!(&normal, RouteOutcome::BrokenRoute { .. }), broken);

            let (options, selected) = destination_options(DataType::Image, &task, &config, &table, "shot.png", None);
            assert_eq!(selected, Some(0));
            assert!(options[0].preserve_route);
            assert_eq!(options[0].label, normal.host_name());
            assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
            assert_eq!(options[0].route_target(&task, &config), None);
            assert_eq!(
                picked_target(Some(1), selected, &options, &task, &config),
                Some(RouteTarget::Instance {
                    id: "s3".into(),
                    name: "My S3".into(),
                    uploader: "AmazonS3".into(),
                })
            );
        }
    }

    #[test]
    fn the_prompt_names_the_file_and_the_destination() {
        let text = prompt("shot.png", Some("Imgur"));
        assert!(text.contains("shot.png") && text.contains("Imgur"), "{text}");
        assert_eq!(prompt("shot.png", None), tr(m::BeforeUploadWindow_ChooseDestination));
    }
}
