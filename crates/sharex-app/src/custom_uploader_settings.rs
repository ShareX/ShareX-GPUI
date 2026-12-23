//! The Custom uploader settings window (`CustomUploaderSettingsWindow.axaml`): the uploader library on the left
//! (search, new, import, duplicate, export, remove, export all, clear all) and the editor of the selected uploader
//! with its Overview, Request, Body, Response and Test sections. Changes apply immediately.

use crate::tool_style::{card, card_title};
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::state::AppState;
use gpui::component::Sizable as _;
use gpui::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, WindowHandle,
};
use indexmap::IndexMap;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr, uploaders as u};
use sharex_theme::Palette;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_icon, text_button_frame, ButtonContent};
use sharex_ui::fields::{by_value, combo, empty_state, input, text_box_for, watermark};
use sharex_ui::flyout::{dismiss_layer, FlyoutEntry, FlyoutMenu};
use sharex_ui::form::{check_box, combo_list};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::text_area::{text_area_box, VerticalContent};
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use sharex_uploaders::custom::{syntax::Parser, CustomUploaderBody, CustomUploaderDestinationType as Dest, HttpMethod};
use sharex_uploaders::http::ResponseInfo;
use sharex_uploaders::{CustomUploaderItem, Interaction, Job};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

/// The icons of the sections: Overview, Request, Body, Response and Test (`section_title` has their names).
const SECTIONS: [&str; 5] = [i::DASHBOARD, i::SEND, i::BRACES, i::REPLY, i::FLASK];
const METHODS: [HttpMethod; 5] = [HttpMethod::GET, HttpMethod::POST, HttpMethod::PUT, HttpMethod::PATCH, HttpMethod::DELETE];
const BODIES: [CustomUploaderBody; 6] =
    [CustomUploaderBody::None, CustomUploaderBody::MultipartFormData, CustomUploaderBody::FormURLEncoded, CustomUploaderBody::JSON, CustomUploaderBody::XML, CustomUploaderBody::Binary];
const KINDS: [Dest; 5] = [Dest::ImageUploader, Dest::TextUploader, Dest::FileUploader, Dest::URLShortener, Dest::URLSharingService];

/// Whether a syntax field accepts request-side input tokens or response-side output tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyntaxTokenSet {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SyntaxToken {
    token: &'static str,
    description: sharex_l10n::Key,
}

const INPUT_TOKENS: &[SyntaxToken] = &[
    SyntaxToken { token: "{input}", description: m::CustomUploaderSettingsWindow_TextOrURLInput },
    SyntaxToken { token: "{filename}", description: m::CustomUploaderSettingsWindow_UploadedFileName },
    SyntaxToken { token: "{random:input1|input2}", description: m::CustomUploaderSettingsWindow_RandomSelection },
    SyntaxToken { token: "{select:input1|input2}", description: m::CustomUploaderSettingsWindow_UserSelection },
    SyntaxToken { token: "{inputbox:title|default_value}", description: m::CustomUploaderSettingsWindow_UserTextInput },
    SyntaxToken { token: "{base64:input}", description: m::CustomUploaderSettingsWindow_Base64Encoding },
];

const OUTPUT_TOKENS: &[SyntaxToken] = &[
    SyntaxToken { token: "{response}", description: m::CustomUploaderSettingsWindow_ResponseText },
    SyntaxToken { token: "{responseurl}", description: m::CustomUploaderSettingsWindow_ResponseOrRedirectionURL },
    SyntaxToken { token: "{header:header_name}", description: m::CustomUploaderSettingsWindow_ResponseHeader },
    SyntaxToken { token: "{json:path}", description: m::CustomUploaderSettingsWindow_JSONPathResponseValue },
    SyntaxToken { token: "{xml:path}", description: m::CustomUploaderSettingsWindow_XPathResponseValue },
    SyntaxToken { token: "{regex:pattern|group}", description: m::CustomUploaderSettingsWindow_RegularExpressionResult },
    SyntaxToken { token: "{filename}", description: m::CustomUploaderSettingsWindow_UploadedFileName },
    SyntaxToken { token: "{random:input1|input2}", description: m::CustomUploaderSettingsWindow_RandomSelection },
    SyntaxToken { token: "{select:input1|input2}", description: m::CustomUploaderSettingsWindow_UserSelection },
    SyntaxToken { token: "{inputbox:title|default_value}", description: m::CustomUploaderSettingsWindow_UserTextInput },
    SyntaxToken { token: "{outputbox:title|text}", description: m::CustomUploaderSettingsWindow_DisplayOutputText },
    SyntaxToken { token: "{base64:input}", description: m::CustomUploaderSettingsWindow_Base64Encoding },
];

/// The `{}` button's tooltip and accessible name (a Rust-only string: C# has no such button).
fn syntax_button_label() -> &'static str {
    tr(m::CustomUploaderSettingsWindow_InsertSyntaxToken)
}

fn syntax_tokens(set: SyntaxTokenSet) -> &'static [SyntaxToken] {
    match set {
        SyntaxTokenSet::Input => INPUT_TOKENS,
        SyntaxTokenSet::Output => OUTPUT_TOKENS,
    }
}

/// Identifies a syntax-capable text box in the editor or syntax-test modal.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SyntaxTarget {
    RequestUrl,
    ParameterValue(usize),
    HeaderValue(usize),
    ArgumentValue(usize),
    FileFormName,
    BodyData,
    ResultUrl,
    ThumbnailUrl,
    DeletionUrl,
    ErrorMessage,
    SyntaxTest,
    /// The syntax test's Response text and Result boxes: `syntax-input` boxes in C#, with the input tokens menu on a
    /// right-click and no button.
    SyntaxTestResponse,
    SyntaxTestResult,
}

impl SyntaxTarget {
    fn token_set(&self) -> SyntaxTokenSet {
        match self {
            Self::RequestUrl | Self::ParameterValue(_) | Self::HeaderValue(_) | Self::ArgumentValue(_) | Self::FileFormName | Self::BodyData | Self::SyntaxTestResponse | Self::SyntaxTestResult => SyntaxTokenSet::Input,
            Self::ResultUrl | Self::ThumbnailUrl | Self::DeletionUrl | Self::ErrorMessage | Self::SyntaxTest => SyntaxTokenSet::Output,
        }
    }

    fn button_id(&self) -> SharedString {
        match self {
            Self::RequestUrl => "syntax-btn-request-url".into(),
            Self::ParameterValue(n) => format!("syntax-btn-param-{n}").into(),
            Self::HeaderValue(n) => format!("syntax-btn-header-{n}").into(),
            Self::ArgumentValue(n) => format!("syntax-btn-arg-{n}").into(),
            Self::FileFormName => "syntax-btn-file-form-name".into(),
            Self::BodyData => "syntax-btn-body-data".into(),
            Self::ResultUrl => "syntax-btn-result-url".into(),
            Self::ThumbnailUrl => "syntax-btn-thumbnail-url".into(),
            Self::DeletionUrl => "syntax-btn-deletion-url".into(),
            Self::ErrorMessage => "syntax-btn-error-message".into(),
            Self::SyntaxTest => "syntax-btn-syntax-test".into(),
            Self::SyntaxTestResponse => "syntax-btn-syntax-test-response".into(),
            Self::SyntaxTestResult => "syntax-btn-syntax-test-result".into(),
        }
    }
}

fn section_title(index: usize) -> &'static str {
    match index {
        0 => tr(m::CustomUploaderSettingsWindow_Overview),
        1 => tr(m::CustomUploaderSettingsWindow_Request),
        2 => tr(m::CustomUploaderSettingsWindow_Body),
        3 => tr(m::CustomUploaderSettingsWindow_Response),
        _ => tr(m::CustomUploaderSettingsWindow_Test),
    }
}

fn kind_name(kind: Dest) -> &'static str {
    match kind {
        k if k == Dest::ImageUploader => tr(m::CustomUploaderSettingsWindow_ImageUploader),
        k if k == Dest::TextUploader => tr(m::CustomUploaderSettingsWindow_TextUploader),
        k if k == Dest::FileUploader => tr(m::CustomUploaderSettingsWindow_FileUploader),
        k if k == Dest::URLShortener => tr(m::CustomUploaderSettingsWindow_URLShortener),
        _ => tr(m::CustomUploaderSettingsWindow_URLSharingService),
    }
}

fn kind_icon(kind: Dest) -> &'static str {
    match kind {
        k if k == Dest::ImageUploader => i::IMAGE,
        k if k == Dest::TextUploader => i::FILE_TEXT,
        k if k == Dest::FileUploader => i::FILE_CODE,
        k if k == Dest::URLShortener => i::LINK,
        _ => i::SHARE,
    }
}

fn body_name(b: CustomUploaderBody) -> &'static str {
    let fallback = match b {
        CustomUploaderBody::None => "No body",
        CustomUploaderBody::MultipartFormData => "Form data (multipart/form-data)",
        CustomUploaderBody::FormURLEncoded => "Form URL encoded (application/x-www-form-urlencoded)",
        CustomUploaderBody::JSON => "JSON (application/json)",
        CustomUploaderBody::XML => "XML (application/xml)",
        CustomUploaderBody::Binary => "Binary",
    };
    sharex_l10n::tr_name(u::CATALOG, &format!("CustomUploaderBody_{}", b.name())).unwrap_or(fallback)
}

type Row = (Entity<InputState>, Entity<InputState>);

/// The inputs of the selected uploader.
struct Fields {
    name: Entity<InputState>,
    request_url: Entity<InputState>,
    file_form_name: Entity<InputState>,
    url: Entity<InputState>,
    thumbnail_url: Entity<InputState>,
    deletion_url: Entity<InputState>,
    error_message: Entity<InputState>,
    data: Entity<TextareaState>,
    parameters: Vec<Row>,
    headers: Vec<Row>,
    arguments: Vec<Row>,
    _subs: Vec<Subscription>,
}

impl Fields {
    /// Each field's focus handle, keyed by its place in the form: the field, and for a key/value row its row and
    /// whether it is the value.
    fn slots(&self, cx: &App) -> Vec<((usize, usize, bool), FocusHandle)> {
        let one = |n: usize, handle: FocusHandle| ((n, 0, false), handle);
        let mut slots: Vec<_> = [&self.name, &self.request_url, &self.file_form_name, &self.url, &self.thumbnail_url, &self.deletion_url, &self.error_message]
            .into_iter()
            .enumerate()
            .map(|(n, state)| one(n, gpui::Focusable::focus_handle(state, cx)))
            .collect();
        slots.push(one(7, gpui::Focusable::focus_handle(&self.data, cx)));
        for (n, rows) in [&self.parameters, &self.headers, &self.arguments].into_iter().enumerate() {
            for (row, (k, v)) in rows.iter().enumerate() {
                slots.push(((8 + n, row, false), gpui::Focusable::focus_handle(k, cx)));
                slots.push(((8 + n, row, true), gpui::Focusable::focus_handle(v, cx)));
            }
        }
        slots
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Combo {
    Method,
    Body,
    /// A kind's combo in the Default uploaders panel.
    Default(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Map {
    Parameters,
    Headers,
    Arguments,
}

// One modal at a time, kept in the view: the size of the syntax test's variant costs nothing worth boxing.
#[allow(clippy::large_enum_variant)]
enum Modal {
    /// `info` is the response the URL syntax is parsed against; the Response text box holds its text.
    SyntaxTest { info: ResponseInfo, response: Entity<TextareaState>, syntax: Entity<InputState>, result: Entity<TextareaState>, _subs: Vec<Subscription> },
    /// The custom uploader each kind uses, one combo per kind (Rust only, D270).
    Defaults,
}

/// The syntax test panel's layout (`IsSyntaxTestVisible` overlay): the card is at most 600 high; its `Grid` puts 12
/// between the header, the scroll viewer and the Close button (`MinWidth="84"`); the scroll viewer's `StackPanel`
/// puts 10 between the groups and keeps 4 from its right edge, and each group 4 between its label and its box.
const SYNTAX_TEST_MAX_HEIGHT: f32 = 600.0;
const SYNTAX_TEST_ROW_GAP: f32 = 12.0;
const SYNTAX_TEST_GROUP_GAP: f32 = 10.0;
const SYNTAX_TEST_LABEL_GAP: f32 = 4.0;
const SYNTAX_TEST_SCROLL_MARGIN: f32 = 4.0;
const SYNTAX_TEST_CLOSE_MIN_WIDTH: f32 = 84.0;

/// The Default uploaders panel (D270): 560 wide; each row a 190 wide label, 10 apart from its combo, whose list is as
/// wide as the combo (560 less the card's padding and 1px border, the label and the gap).
const DEFAULTS_WIDTH: f32 = 560.0;
const DEFAULTS_LABEL_WIDTH: f32 = 190.0;
const DEFAULTS_COLUMN_GAP: f32 = 10.0;
const DEFAULTS_COMBO_WIDTH: f32 = DEFAULTS_WIDTH - 2.0 * (16.0 + 1.0) - DEFAULTS_LABEL_WIDTH - DEFAULTS_COLUMN_GAP;

/// The response the syntax test starts with (`OpenSyntaxTest`): the last test's (`LastResult.ResponseInfo`), or an
/// example JSON response when no test has run or the last one got no response.
fn syntax_test_response(last: Option<&ResponseInfo>) -> ResponseInfo {
    match last {
        Some(last) => ResponseInfo { bytes: Vec::new(), ..last.clone() },
        None => ResponseInfo {
            text: "{\n    \"status\": 200,\n    \"data\": {\n        \"link\": \"https:\\/\\/example.com\\/image.png\"\n    }\n}".into(),
            url: "https://example.com/upload".into(),
            ..Default::default()
        },
    }
}

/// The URL syntax the syntax test starts with: the uploader's URL, or the example response's link.
fn syntax_test_expression(url: &str) -> String {
    if url.is_empty() { "{json:data.link}".into() } else { url.into() }
}

/// What the syntax test shows for `expression` against `info` (`UpdateSyntaxTestResult`): nothing for no syntax, the
/// parsed text, or the error under `Error:`.
fn syntax_test_result(info: &ResponseInfo, expression: &str) -> String {
    if expression.is_empty() {
        return String::new();
    }
    let parser = Parser { file_name: "example.png".into(), response: Some(info.clone()), url_encode: true, ..Default::default() };
    match parser.parse(expression) {
        Ok(r) => r,
        Err(e) => format!("{}\n{e}", tr(m::CustomUploaderSettingsWindow_Error)),
    }
}

pub struct CustomUploaderSettings {
    selected: Option<usize>,
    section: usize,
    search: Entity<InputState>,
    status: String,
    fields: Option<Fields>,
    open_combo: Option<Combo>,
    open_syntax_menu: Option<(SyntaxTarget, Entity<FlyoutMenu>)>,
    testing: bool,
    /// The response of the last test (`LastResult.ResponseInfo`), for the syntax test.
    last_response: Option<ResponseInfo>,
    modal: Option<Modal>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
struct OpenWindow(Option<WindowHandle<CustomUploaderSettings>>);
impl Global for OpenWindow {}

/// Closing the window, by its caption's close button or Escape: the uploaders are saved.
fn closing(_: &mut Window, cx: &mut App) -> bool {
    AppState::get_mut(cx).save_uploaders();
    true
}

/// Opens the window, or activates it when it is open (`CustomUploaderSettingsIntegration.Show`).
pub fn open(cx: &mut App) {
    if !crate::upload::uploader_settings_enabled(cx) {
        return;
    }
    cx.default_global::<OpenWindow>();
    if let Some(handle) = cx.global::<OpenWindow>().0 {
        if handle.update(cx, |_, w, _| w.activate_window()).is_ok() {
            return;
        }
    }
    let Some(opening) = sharex_ui::single_window::begin("custom uploader settings", cx) else { return };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(1120.0), px(760.0)), cx);
    let title = SharedString::from(tr(m::CustomUploaderSettingsWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(900.0), px(620.0))),
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenWindow>().0 = window.window_handle().downcast();
        window.on_window_should_close(cx, closing);
        cx.new(|cx| {
            let search = cx.new(|cx| InputState::new(window, cx));
            let sub = cx.subscribe(&search, |_: &mut CustomUploaderSettings, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            });
            let mut view = CustomUploaderSettings {
                selected: None,
                section: 0,
                search,
                status: tr(m::CustomUploaderSettingsWindow_ChangesApplied).into(),
                fields: None,
                open_combo: None,
                open_syntax_menu: None,
                testing: false,
                last_response: None,
                modal: None,
                focus: sharex_ui::focus::initial_focus(window, cx),
                _subs: vec![sub],
            };
            // `LoadUploaders`: the window opens on `Uploaders[CustomImageUploaderSelected]` (kept in range, as
            // `NormalizeSelections` does).
            let initial = initial_selection(uploaders(cx).len(), AppState::get(cx).uploaders.custom_image_uploader_selected);
            view.select(initial, window, cx);
            view
        })
    });
    opening.detached(result, "custom uploader settings window", cx);
}

/// The uploaders were replaced (a settings import or reset): an open window shows the ones there are now, or its boxes
/// would write the old uploader over the new one at its place in the list.
pub(crate) fn reload(cx: &mut App) {
    let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) else { return };
    let _ = handle.update(cx, |view, window, cx| {
        view.modal = None;
        let initial = initial_selection(uploaders(cx).len(), AppState::get(cx).uploaders.custom_image_uploader_selected);
        view.select(initial, window, cx);
    });
}

/// The uploader the window opens on: the image uploader's, within the list; none when the list is empty.
pub(crate) fn initial_selection(count: usize, image_selected: i32) -> Option<usize> {
    (count > 0).then(|| (image_selected.max(0) as usize).min(count - 1))
}

/// A test upload's data, file name and input.
type TestSample = (Option<sharex_uploaders::UploadData>, &'static str, String);

/// The data, file name and input of a test upload (`RunTestAsync`): the ShareX logo, the `text` of the Text upload
/// dialog, or the ShareX website to shorten or share. `None` for an empty text, which cancels the test.
fn test_sample(kind: Dest, text: Option<String>) -> Option<TestSample> {
    const LOGO: &[u8] = crate::about_window::LOGO_PNG;
    Some(match kind {
        k if k == Dest::TextUploader => {
            let text = text.filter(|t| !t.is_empty())?;
            (Some(text.as_bytes().into()), "Test.txt", text)
        }
        k if k == Dest::URLShortener || k == Dest::URLSharingService => (None, "", "https://getsharex.com".into()),
        _ => (Some(LOGO.into()), "Test.png", String::new()),
    })
}

fn uploaders(cx: &App) -> &Vec<CustomUploaderItem> {
    &AppState::get(cx).uploaders.custom_uploaders_list
}

/// `FixSelection`: a kind's selected uploader after the one at `removed` went. The removed one itself moves to
/// `reset`, the last uploader; one after it moves up.
fn fix_selection(selection: i32, removed: i32, reset: i32) -> i32 {
    if selection == removed {
        reset
    } else if selection > removed {
        selection - 1
    } else {
        selection
    }
}

/// The uploader `kind` uses when its destination is a custom uploader (`Custom*Selected`).
fn default_index(config: &sharex_uploaders::UploadersConfig, kind: Dest) -> i32 {
    match kind {
        k if k == Dest::ImageUploader => config.custom_image_uploader_selected,
        k if k == Dest::TextUploader => config.custom_text_uploader_selected,
        k if k == Dest::FileUploader => config.custom_file_uploader_selected,
        k if k == Dest::URLShortener => config.custom_url_shortener_selected,
        _ => config.custom_url_sharing_service_selected,
    }
}

/// Makes uploader `index` the one `kind` uses.
fn set_default(config: &mut sharex_uploaders::UploadersConfig, kind: Dest, index: i32) {
    let slot = match kind {
        k if k == Dest::ImageUploader => &mut config.custom_image_uploader_selected,
        k if k == Dest::TextUploader => &mut config.custom_text_uploader_selected,
        k if k == Dest::FileUploader => &mut config.custom_file_uploader_selected,
        k if k == Dest::URLShortener => &mut config.custom_url_shortener_selected,
        _ => &mut config.custom_url_sharing_service_selected,
    };
    *slot = index;
}

/// The kinds uploader `index` is the default for and can upload (its Capabilities), in `KINDS` order. A kind whose
/// default it is but that it does not declare is left out: with one uploader every kind points at it.
fn default_kinds(config: &sharex_uploaders::UploadersConfig, index: usize) -> Vec<Dest> {
    let Some(item) = config.custom_uploaders_list.get(index) else { return Vec::new() };
    KINDS.into_iter().filter(|k| item.destination_type.contains(*k) && default_index(config, *k) == index as i32).collect()
}

/// "Default for: Image uploader, File uploader", or nothing for no kinds.
fn default_for_text(kinds: &[Dest]) -> Option<String> {
    (!kinds.is_empty()).then(|| tr(m::CustomUploaderSettingsWindow_DefaultFor).replace("{0}", &kinds.iter().map(|k| kind_name(*k)).collect::<Vec<_>>().join(", ")))
}

/// `OnClearClick`'s question.
fn clear_box() -> crate::message_box::MessageBox {
    use crate::message_box::{Buttons, Icon, MessageBox};
    MessageBox::new(tr(m::CustomUploaderSettingsWindow_ClearConfirmation), tr(m::CustomUploaderSettingsWindow_ConfirmationTitle), Buttons::YesNo).icon(Icon::Question)
}

impl CustomUploaderSettings {
    /// The uploaders that match the search, with their indexes.
    fn filtered(&self, cx: &App) -> Vec<(usize, String, String)> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        uploaders(cx)
            .iter()
            .enumerate()
            .map(|(i, u)| (i, u.display_name(), sharex_uploaders::url::host_name(&u.request_url)))
            .filter(|(_, title, host)| query.is_empty() || title.to_lowercase().contains(&query) || host.to_lowercase().contains(&query))
            .collect()
    }

    fn select(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index.filter(|i| *i < uploaders(cx).len());
        self.open_combo = None;
        self.open_syntax_menu = None;
        // A right press selects without moving the focus, and in Avalonia the focused field stays (its binding moves to
        // the new uploader): give the focus to the same field of the new one, if its body type shows that field.
        let body = self.selected.map(|i| uploaders(cx)[i].body);
        let shown = |(field, _, _): (usize, usize, bool)| match field {
            2 => body == Some(CustomUploaderBody::MultipartFormData),
            7 => matches!(body, Some(CustomUploaderBody::JSON | CustomUploaderBody::XML)),
            10 => matches!(body, Some(CustomUploaderBody::MultipartFormData | CustomUploaderBody::FormURLEncoded)),
            _ => true,
        };
        let focused = self.fields.as_ref().and_then(|f| f.slots(cx).into_iter().find(|(_, h)| h.is_focused(window)).map(|(slot, _)| slot)).filter(|slot| shown(*slot));
        self.fields = self.selected.map(|i| self.build_fields(uploaders(cx)[i].clone(), window, cx));
        if let Some(handle) = focused.and_then(|slot| self.fields.as_ref()?.slots(cx).into_iter().find(|(s, _)| *s == slot).map(|(_, h)| h)) {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    fn build_fields(&self, item: CustomUploaderItem, window: &mut Window, cx: &mut Context<Self>) -> Fields {
        let mut subs = Vec::new();
        let mut text = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
            subs.push(cx.subscribe(&state, |this: &mut Self, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.apply(cx);
                }
            }));
            state
        };
        let name = text(&item.name, window, cx);
        let request_url = text(&item.request_url, window, cx);
        let file_form_name = text(&item.file_form_name, window, cx);
        let url = text(&item.url, window, cx);
        let thumbnail_url = text(&item.thumbnail_url, window, cx);
        let deletion_url = text(&item.deletion_url, window, cx);
        let error_message = text(&item.error_message, window, cx);
        let mut rows = |map: &Option<IndexMap<String, String>>, window: &mut Window, cx: &mut Context<Self>| -> Vec<Row> {
            map.iter().flatten().map(|(k, v)| (text(k, window, cx), text(v, window, cx))).collect()
        };
        let parameters = rows(&item.parameters, window, cx);
        let headers = rows(&item.headers, window, cx);
        let arguments = rows(&item.arguments, window, cx);
        let data_text = item.data.clone();
        // `TextWrapping="NoWrap"`: a long line runs off to the right and the box scrolls sideways.
        let data = cx.new(|cx| sharex_ui::text_area::centred(TextareaState::new(window, cx).soft_wrap(false), cx).default_value(data_text));
        subs.push(cx.subscribe(&data, |this: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.apply(cx);
            }
        }));
        Fields { name, request_url, file_form_name, url, thumbnail_url, deletion_url, error_message, data, parameters, headers, arguments, _subs: subs }
    }

    /// Writes the inputs into the selected uploader.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let (Some(index), Some(f)) = (self.selected, &self.fields) else { return };
        let v = |s: &Entity<InputState>| s.read(cx).value().to_string();
        let map = |rows: &Vec<Row>| -> Option<IndexMap<String, String>> {
            let m = rows_to_map(rows.iter().map(|(k, val)| (v(k), v(val))));
            (!m.is_empty()).then_some(m)
        };
        let values = (
            v(&f.name),
            v(&f.request_url),
            v(&f.file_form_name),
            v(&f.url),
            v(&f.thumbnail_url),
            v(&f.deletion_url),
            v(&f.error_message),
            f.data.read(cx).value().to_string(),
            map(&f.parameters),
            map(&f.headers),
            map(&f.arguments),
        );
        if let Some(item) = AppState::get_mut(cx).uploaders.custom_uploaders_list.get_mut(index) {
            (item.name, item.request_url, item.file_form_name, item.url, item.thumbnail_url, item.deletion_url, item.error_message, item.data, item.parameters, item.headers, item.arguments) =
                values;
        }
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut CustomUploaderItem)) {
        if let Some(item) = self.selected.and_then(|i| AppState::get_mut(cx).uploaders.custom_uploaders_list.get_mut(i)) {
            f(item);
        }
        cx.notify();
    }

    fn add_row(&mut self, map: Map, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = self.fields.as_mut() else { return };
        let key = cx.new(|cx| InputState::new(window, cx));
        let value = cx.new(|cx| InputState::new(window, cx));
        for s in [&key, &value] {
            fields._subs.push(cx.subscribe(s, |this: &mut Self, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.apply(cx);
                }
            }));
        }
        match map {
            Map::Parameters => fields.parameters.push((key, value)),
            Map::Headers => fields.headers.push((key, value)),
            Map::Arguments => fields.arguments.push((key, value)),
        }
        cx.notify();
    }

    fn remove_row(&mut self, map: Map, index: usize, cx: &mut Context<Self>) {
        let Some(fields) = self.fields.as_mut() else { return };
        let rows = match map {
            Map::Parameters => &mut fields.parameters,
            Map::Headers => &mut fields.headers,
            Map::Arguments => &mut fields.arguments,
        };
        if index < rows.len() {
            rows.remove(index);
        }
        self.open_syntax_menu = None;
        self.apply(cx);
    }

    fn add(&mut self, item: CustomUploaderItem, window: &mut Window, cx: &mut Context<Self>) {
        let list = &mut AppState::get_mut(cx).uploaders.custom_uploaders_list;
        list.push(item);
        let index = list.len() - 1;
        self.select(Some(index), window, cx);
    }

    fn new_uploader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(CustomUploaderItem::new(), window, cx);
        self.section = 0;
        self.status = tr(m::CustomUploaderSettingsWindow_NewCreated).into();
    }

    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected.and_then(|i| uploaders(cx).get(i).cloned()) else { return };
        self.add(item, window, cx);
        self.status = tr(m::CustomUploaderSettingsWindow_Duplicated).into();
    }

    /// Removes an uploader and keeps the selected uploader of each kind pointing at the same item.
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected else { return };
        let config = &mut AppState::get_mut(cx).uploaders;
        if index >= config.custom_uploaders_list.len() {
            return;
        }
        config.custom_uploaders_list.remove(index);
        let len = config.custom_uploaders_list.len() as i32;
        for s in [
            &mut config.custom_image_uploader_selected,
            &mut config.custom_text_uploader_selected,
            &mut config.custom_file_uploader_selected,
            &mut config.custom_url_shortener_selected,
            &mut config.custom_url_sharing_service_selected,
        ] {
            *s = fix_selection(*s, index as i32, (len - 1).max(0));
        }
        // The one at the removed place, or the first one the search shows when the search hides it.
        let next = if len == 0 { None } else { Some(index.min(len as usize - 1)) };
        let filtered = self.filtered(cx);
        let next = next.filter(|n| filtered.iter().any(|(i, _, _)| i == n)).or_else(|| filtered.first().map(|(i, _, _)| *i));
        self.select(next, window, cx);
        self.status = tr(m::CustomUploaderSettingsWindow_Removed).into();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let handle = window.window_handle();
        crate::message_box::show(
            clear_box(),
            Some(window),
            move |answer, _, cx| {
                if answer != crate::message_box::DialogResult::Yes {
                    return;
                }
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        let config = &mut AppState::get_mut(cx).uploaders;
                        config.custom_uploaders_list.clear();
                        config.custom_image_uploader_selected = 0;
                        config.custom_text_uploader_selected = 0;
                        config.custom_file_uploader_selected = 0;
                        config.custom_url_shortener_selected = 0;
                        config.custom_url_sharing_service_selected = 0;
                        this.select(None, window, cx);
                        this.status = tr(m::CustomUploaderSettingsWindow_AllRemoved).into();
                    });
                });
            },
            cx,
        );
    }

    fn import_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut imported = 0;
        for path in paths {
            match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|t| CustomUploaderItem::from_json(&t)) {
                Ok(item) => {
                    self.add(item, window, cx);
                    imported += 1;
                }
                Err(e) => self.status = format!("{}: {e}", path.display()),
            }
        }
        if imported > 0 {
            self.status = tr(m::CustomUploaderSettingsWindow_ImportedCount).replace("{0}", &imported.to_string());
        }
        cx.notify();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::custom_uploader_types()).multiple(true).title(tr(m::CustomUploaderSettingsWindow_ImportDialogTitle)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.import_paths(paths, window, cx));
            }
        })
        .detach();
    }

    /// Why an uploader cannot be exported, if it cannot.
    fn export_error(item: &CustomUploaderItem) -> Option<&'static str> {
        if item.request_url.trim().is_empty() {
            Some(tr(m::CustomUploaderSettingsWindow_RequestURLRequired))
        } else if item.destination_type.is_empty() {
            Some(tr(m::CustomUploaderSettingsWindow_DestinationRequired))
        } else {
            None
        }
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected.and_then(|i| uploaders(cx).get(i).cloned()) else {
            self.status = tr(m::CustomUploaderSettingsWindow_SelectToExport).into();
            return;
        };
        if let Some(e) = Self::export_error(&item) {
            self.status = e.into();
            cx.notify();
            return;
        }
        let dir = dirs::desktop_dir().unwrap_or_default();
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&item.file_name()), &[sharex_ui::save_dialog::FileType::new(tr(m::CustomUploaderSettingsWindow_CustomUploaderFileType), &["sxcu"])], cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let result = std::fs::write(&path, item.to_json());
                let _ = this.update(cx, |this, cx| {
                    this.status = match result {
                        Ok(()) => tr(m::CustomUploaderSettingsWindow_ExportedOne).replace("{0}", &item.display_name()),
                        Err(e) => e.to_string(),
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn export_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = uploaders(cx).clone();
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(tr(m::CustomUploaderSettingsWindow_ExportAllDialogTitle)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(dir) = paths.into_iter().next() {
                    let mut names = std::collections::HashSet::new();
                    let exported = items
                        .iter()
                        .filter(|i| Self::export_error(i).is_none())
                        .filter(|i| std::fs::write(dir.join(unique_file_name(&i.file_name(), &mut names)), i.to_json()).is_ok())
                        .count();
                    let _ = this.update(cx, |this, cx| {
                        this.status = tr(m::CustomUploaderSettingsWindow_ExportedCount).replace("{0}", &exported.to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// `OnUpdateFolderClick`, shown in developer mode: rewrites every `.sxcu` file in a folder the way ShareX exports
    /// it now, so older files pick up the current format.
    fn update_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(tr(m::CustomUploaderSettingsWindow_UpdateFolderDialogTitle)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(dir) = paths.into_iter().next()
            {
                let updated = update_folder(&dir);
                let _ = this.update(cx, |this, cx| {
                    this.status = tr(m::CustomUploaderSettingsWindow_UpdatedCount).replace("{0}", &updated.to_string());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Resolves uploader `index` (the one selected in the library) and checks `IsUploadAllowed` when not already
    /// testing.
    fn prepare_test(testing: bool, index: Option<usize>, cx: &mut App) -> Option<CustomUploaderItem> {
        let item = uploaders(cx).get(index?).cloned()?;
        if testing || !crate::upload::is_upload_allowed(cx) {
            return None;
        }
        Some(item)
    }

    /// A Test button: tests `kind` with the uploader selected in the library. A text uploader asks for the text
    /// first, in the Text upload dialog holding the sample, and uploads only when it is confirmed (`OnTestTextClick`).
    fn test(&mut self, kind: Dest, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.selected;
        if kind != Dest::TextUploader {
            return self.run_test(kind, index, None, cx);
        }
        if Self::prepare_test(self.testing, index, cx).is_none() {
            return;
        }
        let this = cx.weak_entity();
        let handle = window.window_handle();
        let sample = tr(m::CustomUploaderSettingsWindow_TextUploadSample).to_string();
        crate::upload_dialogs::ask_upload_text(sample, move |text, cx| {
            let Some(text) = text else { return };
            let _ = handle.update(cx, |_, _, cx| this.update(cx, |this, cx| this.run_test(kind, index, Some(text), cx)));
        }, cx);
    }

    /// Uploads a sample of `kind` with uploader `index` (`TestAsync`); `text` is what a text uploader sends.
    fn run_test(&mut self, kind: Dest, index: Option<usize>, text: Option<String>, cx: &mut Context<Self>) {
        // The test upload is a real request, so it goes through the proxy like any other.
        let proxy = crate::upload::job_proxy(&AppState::get(cx).config);
        let Some(item) = Self::prepare_test(self.testing, index, cx) else { return };
        let Some((data, file_name, input)) = test_sample(kind, text) else {
            self.status = tr(m::CustomUploaderSettingsWindow_TestCancelled).into();
            cx.notify();
            return;
        };
        self.testing = true;
        self.status = tr(m::CustomUploaderSettingsWindow_Testing).replace("{0}", &item.display_name());
        // The prompts of a real upload: `{inputbox:...}` and `{select:...}` ask, `{outputbox:...}` shows (#1597).
        let interaction: Arc<dyn Interaction> = Arc::new(crate::upload_dialogs::AppInteraction::new(cx));
        let task = sharex_ui::large_stack::spawn("custom-uploader-test", move || {
            let job = Job { proxy, ..Default::default() };
            let mut temp = sharex_uploaders::UploadersConfig::default();
            temp.custom_uploaders_list.push(item);
            sharex_uploaders::services::custom(&job, &temp, kind, 0, data, file_name, &input, &interaction)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| sharex_uploaders::UploadResult {
                errors: vec![e.to_string()],
                ..Default::default()
            });
            let _ = this.update(cx, |this, cx| {
                this.testing = false;
                this.last_response = result.response_info.clone();
                this.status = tr(if result.is_error() { m::CustomUploaderSettingsWindow_TestFailed } else { m::CustomUploaderSettingsWindow_TestCompleted }).into();
                crate::response_window::show(result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_syntax_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_combo = None;
        self.open_syntax_menu = None;
        let syntax_text = syntax_test_expression(&self.fields.as_ref().map(|f| f.url.read(cx).value().to_string()).unwrap_or_default());
        let info = syntax_test_response(self.last_response.as_ref());
        let response_text = info.text.clone();
        // `TextWrapping="NoWrap"`, with a horizontal scroll bar.
        let response = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(response_text)));
        let syntax = cx.new(|cx| InputState::new(window, cx).default_value(syntax_text));
        // `IsReadOnly`, `AcceptsReturn`, `TextWrapping="Wrap"`.
        let result = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(true)));
        let mut subs = Vec::new();
        // Only an edit re-parses, as the reference's bindings do: focus changes leave the result (and a selection in it).
        subs.push(cx.subscribe_in(&response, window, |this: &mut Self, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Change) {
                this.update_syntax_test(window, cx);
            }
        }));
        subs.push(cx.subscribe_in(&syntax, window, |this: &mut Self, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Change) {
                this.update_syntax_test(window, cx);
            }
        }));
        // The window focuses the URL syntax with the caret at its end.
        syntax.update(cx, |s, cx| {
            let end = s.value().len();
            s.set_selected_range(end..end, cx);
            s.focus(window, cx);
        });
        self.modal = Some(Modal::SyntaxTest { info, response, syntax, result, _subs: subs });
        self.update_syntax_test(window, cx);
    }

    fn update_syntax_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::SyntaxTest { info, response, syntax, result, .. }) = &self.modal else { return };
        let info = ResponseInfo { text: response.read(cx).value().to_string(), ..info.clone() };
        let text = syntax_test_result(&info, &syntax.read(cx).value());
        let result = result.clone();
        // An edit that leaves the result as it was keeps its text (and a selection in it).
        result.set_text_if_changed(text, window, cx);
        cx.notify();
    }

    fn toggle_syntax_menu(&mut self, target: SyntaxTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_syntax_menu.as_ref().is_some_and(|(open, _)| open == &target) {
            self.open_syntax_menu = None;
            cx.notify();
            return;
        }
        self.open_combo = None;
        let entity = cx.entity().downgrade();
        let close_entity = entity.clone();
        let window_handle = window.window_handle();
        let menu_target = target.clone();
        let menu_id = SharedString::from(format!("{}-flyout", target.button_id()));
        let menu = cx.new(|_| {
            FlyoutMenu::new(
                menu_id,
                move |_| syntax_entries(&entity, &menu_target, Descriptions::Beside, window_handle),
                move |_, cx| {
                    let _ = close_entity.update(cx, |this, cx| {
                        this.open_syntax_menu = None;
                        cx.notify();
                    });
                },
            )
        });
        self.open_syntax_menu = Some((target, menu));
        cx.notify();
    }

    /// The variables menu C# sets as a syntax box's `ContextMenu` (`AttachSyntaxMenu`), on a right-click: the tokens
    /// the box's button lists, each with its description as its tooltip.
    fn syntax_menu(&self, target: SyntaxTarget, cx: &Context<Self>) -> impl Fn(gpui::AnyWindowHandle, &App) -> Vec<FlyoutEntry> + 'static {
        let entity = cx.entity().downgrade();
        move |window_handle, _| syntax_entries(&entity, &target, Descriptions::Tooltip, window_handle)
    }

    fn insert_syntax_token(&mut self, target: &SyntaxTarget, token: &str, window: &mut Window, cx: &mut Context<Self>) {
        macro_rules! replace_and_focus {
            ($state:expr) => {{
                let state = $state.clone();
                state.update(cx, |s, cx| {
                    // `replace` swaps the active selection (or inserts at caret) without resetting scroll.
                    s.replace(token, window, cx);
                    s.focus(window, cx);
                });
            }};
        }
        match target {
            SyntaxTarget::BodyData => {
                let Some(f) = &self.fields else { return };
                replace_and_focus!(f.data);
                self.apply(cx);
            }
            SyntaxTarget::SyntaxTest => {
                let Some(Modal::SyntaxTest { syntax, .. }) = &self.modal else { return };
                replace_and_focus!(syntax);
                self.update_syntax_test(window, cx);
            }
            SyntaxTarget::SyntaxTestResponse => {
                let Some(Modal::SyntaxTest { response, .. }) = &self.modal else { return };
                replace_and_focus!(response);
                self.update_syntax_test(window, cx);
            }
            SyntaxTarget::SyntaxTestResult => {
                let Some(Modal::SyntaxTest { result, .. }) = &self.modal else { return };
                replace_and_focus!(result);
            }
            _ => {
                let Some(f) = &self.fields else { return };
                let state = match target {
                    SyntaxTarget::RequestUrl => Some(&f.request_url),
                    SyntaxTarget::ParameterValue(idx) => f.parameters.get(*idx).map(|(_, v)| v),
                    SyntaxTarget::HeaderValue(idx) => f.headers.get(*idx).map(|(_, v)| v),
                    SyntaxTarget::ArgumentValue(idx) => f.arguments.get(*idx).map(|(_, v)| v),
                    SyntaxTarget::FileFormName => Some(&f.file_form_name),
                    SyntaxTarget::ResultUrl => Some(&f.url),
                    SyntaxTarget::ThumbnailUrl => Some(&f.thumbnail_url),
                    SyntaxTarget::DeletionUrl => Some(&f.deletion_url),
                    SyntaxTarget::ErrorMessage => Some(&f.error_message),
                    SyntaxTarget::BodyData | SyntaxTarget::SyntaxTest | SyntaxTarget::SyntaxTestResponse | SyntaxTarget::SyntaxTestResult => None,
                }
                .cloned();
                if let Some(state) = state {
                    replace_and_focus!(state);
                    self.apply(cx);
                }
            }
        }
    }
}

// --- Rendering ---

fn field_label(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(text.into())
}

/// The items of `target`'s syntax tokens menu: each inserts its token into the box.
fn syntax_entries(entity: &gpui::WeakEntity<CustomUploaderSettings>, target: &SyntaxTarget, descriptions: Descriptions, window_handle: gpui::AnyWindowHandle) -> Vec<FlyoutEntry> {
    let (entity, target) = (entity.clone(), target.clone());
    token_entries(target.token_set(), descriptions, move |token, cx| {
        let (entity, target) = (entity.clone(), target.clone());
        // Menu click runs while the window handles the event; defer updating the input until it finishes.
        cx.defer(move |cx| {
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.insert_syntax_token(&target, token, window, cx);
                });
            });
        });
    })
}

/// Where a syntax tokens menu shows each token's description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Descriptions {
    /// Beside the token, as the item's gesture text: the menu of the box's "Insert syntax token" button, which the C#
    /// app doesn't have (#844).
    Beside,
    /// As the item's tooltip, the item showing only its token: the box's right-click menu, as C#'s `AttachSyntaxMenu`
    /// builds it (`MenuItem { Header = token }` with `ToolTip.SetTip(item, description)`). SemiBold, as the tip of a
    /// `MenuItem` in a `TextBox`'s `ContextMenu` is, with no `Button` around it: measured on the reference (#1104),
    /// "Input text (only usable with text uploaders)" is a 273x32 tip whose text is 254 wide.
    Tooltip,
}

/// A syntax tokens menu: each token, with its description as `descriptions` says, inserted with `insert`.
fn token_entries(set: SyntaxTokenSet, descriptions: Descriptions, insert: impl Fn(&'static str, &mut App) + Clone + 'static) -> Vec<FlyoutEntry> {
    syntax_tokens(set)
        .iter()
        .map(|entry| {
            let (insert, token) = (insert.clone(), entry.token);
            let item = FlyoutEntry::item(token, "", move |cx| insert(token, cx));
            match descriptions {
                Descriptions::Beside => item.gesture(tr(entry.description)),
                Descriptions::Tooltip => item.tooltip(tr(entry.description)),
            }
        })
        .collect()
}

/// `Synchronize`: the rows with a name; of two with the same name the first counts, so a name that is another's while it
/// is being typed takes nothing from it.
fn rows_to_map(rows: impl Iterator<Item = (String, String)>) -> IndexMap<String, String> {
    let mut map = IndexMap::new();
    for (key, value) in rows.filter(|(key, _)| !key.trim().is_empty()) {
        map.entry(key).or_insert(value);
    }
    map
}

/// `FormatData`: the request data laid out by its kind (`Helpers.JSONFormat`, `Helpers.XMLFormat`); `None` for blank data.
fn format_body(body: CustomUploaderBody, text: &str, pretty: bool) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    if body == CustomUploaderBody::XML {
        return crate::response_window::format_xml(text).map(Some);
    }
    let value = serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())?;
    let out = if pretty { serde_json::to_string_pretty(&value) } else { serde_json::to_string(&value) };
    out.map(Some).map_err(|e| e.to_string())
}

/// Which of a key/value editor's rows have a name another row has too (`CustomUploaderKeyValueCollection.Synchronize`:
/// names compared as they are, empty names never).
fn duplicate_keys(keys: &[String]) -> Vec<bool> {
    keys.iter().map(|k| !k.is_empty() && keys.iter().filter(|other| *other == k).count() > 1).collect()
}

/// `TextBox.dense`: min height 30, padding 7,4, with its watermark. `name` names it for screen readers: the label
/// drawn above it, or its watermark when it has none (D034). A syntax box gets its syntax tokens menu on a right-click.
fn dense(state: &Entity<InputState>, mark: Option<&'static str>, name: &'static str, syntax: Option<sharex_ui::text_menu::TextBoxMenu>, p: &Palette, cx: &App) -> gpui::Div {
    let is_syntax = syntax.is_some();
    let text_box = syntax.unwrap_or_else(|| sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), name), state));
    text_box_for(&gpui::Focusable::focus_handle(state, cx), true, p)
        .min_h(px(30.0))
        .h(px(30.0))
        .px(px(7.0))
        .when(is_syntax, |d| d.text_font(crate::main_window::monospace_font()))
        .child(div().flex_1().relative().child(text_box).children(mark.and_then(|m| watermark(state, m, 0.0, cx))))
}

/// A `Button.compact`'s `StackPanel Orientation="Horizontal" Spacing="6"` holding an `IconPresenter FontSize="15"` and
/// a `TextBlock` (New, Import, Test URL syntax): [`sharex_ui::fields::icon_label_sized`]. The `TextBlock` takes ShareX's
/// text font, not the button content's.
fn icon_label_15(icon: impl FnOnce(f32) -> sharex_ui::Icon, label: &'static str, font: &'static str) -> gpui::Div {
    sharex_ui::fields::icon_label_sized(15.0, sharex_ui::form::text_block_line_scaled(sharex_ui::fields::BUTTON_FONT_SIZE), 6.0, icon, div().text_font(font).child(sharex_ui::rounded_text::rounded_text(label)))
}

/// `Button.compact` (height 30, padding 10,4) holding `content`, its text in the colour of each state.
fn compact(id: impl Into<gpui::ElementId>, content: ButtonContent, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::content_text(text_button_frame(id, content, enabled, p))
        .h(px(30.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .font_weight(FontWeight::NORMAL)
}

impl CustomUploaderSettings {
    fn library(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let font = Theme::get(cx).font_family;
        let filtered = self.filtered(cx);
        let total = uploaders(cx).len();
        let count = if filtered.len() == total {
            tr(if total == 1 { m::CustomUploaderSettingsWindow_UploaderCount } else { m::CustomUploaderSettingsWindow_UploaderCountPlural }).replace("{0}", &total.to_string())
        } else {
            tr(m::CustomUploaderSettingsWindow_FilteredUploaderCount).replace("{0}", &filtered.len().to_string()).replace("{1}", &total.to_string())
        };
        let has_selection = self.selected.is_some();
        // A `ListBox`: one tab stop, the arrow keys move the selection.
        let focus = sharex_ui::focus::list_focus("uploader-list", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let active = sharex_ui::focus::keyboard_item(filtered.iter().position(|(i, _, _)| self.selected == Some(*i)), filtered.len());
        let rows: Vec<usize> = filtered.iter().map(|(i, _, _)| *i).collect();
        let pointer = sharex_ui::list_item::pointer("uploader-list", |k| k.parse().is_ok_and(|i: usize| rows.contains(&i)), window, cx);
        let scroll = sharex_ui::focus::keyed_scroll("uploader-list", window, cx);
        let view = cx.entity().downgrade();
        let to = scroll.clone();
        let select = move |n: usize, window: &mut Window, cx: &mut gpui::App| {
            to.scroll_to_item(n);
            let _ = view.update(cx, |this, cx| this.select(Some(rows[n]), window, cx));
        };
        let list = sharex_ui::a11y::list_box(div().id("uploader-list"), filtered.len()).track_scroll(&scroll);
        let mut list = sharex_ui::focus::list_keys(list, &focus, filtered.len(), active, sharex_ui::focus::ListKind::Vertical, select).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(2.0)).child(sharex_ui::list_item::exit_tracker(&pointer));
        for (n, (index, title, host)) in filtered.iter().enumerate() {
            let index = *index;
            let selected = self.selected == Some(index);
            let focus = focus.clone();
            let fg = if selected { p.accent_foreground } else { p.text };
            // Rust only (D270): the kinds this uploader is the default for, as icons after its name.
            let kinds = default_kinds(&AppState::get(cx).uploaders, index);
            let default_for = default_for_text(&kinds);
            let mut a11y = sharex_ui::a11y::OptionA11y::new(title.clone(), n, selected, focus.is_focused(window) && active == Some(n));
            if let Some(text) = &default_for {
                a11y = a11y.description(text.clone());
            }
            let default_icons = default_for.map(|text| {
                div()
                    .id(("uploader-defaults", index))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .children(kinds.iter().map(|k| icon(kind_icon(*k), 13.0, if selected { p.accent_foreground } else { p.accent_icon })))
                    .tip(text)
            });
            list = list.child(
                a11y
                    .apply(div().id(("uploader", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .rounded(px(4.0))
                    .px(px(7.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(selected, |d| d.bg(accent_gradient(&p)))
                    // `Control.Background.Hover` under the pointer, which the press holds (#697).
                    .map(|d| sharex_ui::list_item::hover_fill(d, index.to_string().into(), (!selected).then_some(p.control_background_hover), &pointer, window, cx))
                    .child(div().size(px(29.0)).flex_none().rounded(px(4.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(i::BRACES, 15.0, if selected { p.accent_foreground } else { p.accent_icon })))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(hsla(fg)).child(title.clone()))
                            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.0)).text_color(hsla(if selected { p.accent_foreground } else { p.text_secondary })).child(host.clone())),
                    )
                    .children(default_icons)
                    .when(ring && active == Some(n), |d| d.child(sharex_ui::combo::focus_ring(&p)))
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &focus, n, active, move |window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if this.selected != Some(index) {
                                    this.select(Some(index), window, cx);
                                }
                            });
                        })
                    }),
            );
        }
        let empty_text = if total == 0 { tr(m::CustomUploaderSettingsWindow_CreateOrImport) } else { tr(m::CustomUploaderSettingsWindow_NoSearchMatches) };
        div()
            .w(px(260.0))
            .flex_none()
            .h_full()
            .bg(hsla(p.background_toolbar))
            .scaled_border_r(1.0)
            .border_color(hsla(p.border))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(tr(m::CustomUploaderSettingsWindow_UploaderLibrary)))
                            .child(field_label(count, &p)),
                    )
                    // Rust only (D270): the Test section's combos are where C# keeps the defaults.
                    .child(
                        sharex_ui::controls::IconButton::new("default-uploaders", i::STAR)
                            .size(30.0)
                            .icon_size(16.0)
                            .disabled(total == 0)
                            .tooltip(tr(m::CustomUploaderSettingsWindow_DefaultUploaders))
                            .on_click(cx.listener(|this, _, _, cx| this.open_defaults(cx))),
                    )
                    .child(
                        sharex_ui::controls::IconButton::new("guide", i::HELP)
                            .size(30.0)
                            .icon_size(16.0)
                            .tooltip(tr(m::CustomUploaderSettingsWindow_Guide))
                            .on_click(|_, _, _| sharex_core::shell::open_url("https://getsharex.com/docs/custom-uploader")),
                    ),
            )
            .child(
                text_box_for(&gpui::Focusable::focus_handle(&self.search, cx), true, &p)
                    .relative()
                    .min_h(px(30.0))
                    .h(px(30.0))
                    .pl(px(29.0))
                    .child(div().absolute().left(px(9.0)).top_0().bottom_0().flex().items_center().child(icon(i::SEARCH, 15.0, p.text)))
                    // Named after its watermark: it has no label (D034).
                    .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(&self.search), tr(m::CustomUploaderSettingsWindow_SearchUploaders)), &self.search)).children(watermark(&self.search, tr(m::CustomUploaderSettingsWindow_SearchUploaders), 0.0, cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(5.0))
                    .child(sharex_ui::a11y::name(compact("new", ButtonContent::Primary, true, &p), tr(m::CustomUploaderSettingsWindow_New)).flex_1().h(px(40.0)).child(icon_label_15(|size| icon(i::PLUS, size, p.accent_foreground), tr(m::CustomUploaderSettingsWindow_New), font)).on_click(cx.listener(|this, _, w, cx| this.new_uploader(w, cx))))
                    .child(sharex_ui::a11y::name(compact("import", ButtonContent::TextBlock, true, &p), tr(m::CustomUploaderSettingsWindow_Import)).flex_1().h(px(40.0)).child(icon_label_15(|size| button_icon(i::DOWNLOAD, size, false, true, &p), tr(m::CustomUploaderSettingsWindow_Import), font)).on_click(cx.listener(|this, _, w, cx| this.import(w, cx)))),
            )
            .child(if filtered.is_empty() { div().flex_1().relative().child(empty_state(i::SEARCH, 24.0, p.text_secondary, empty_text, &p).px(px(16.0)).text_size(px(12.0)).text_center()).into_any_element() } else { list.vertical_scroll_bar(&scroll, cx).into_any_element() })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(sharex_ui::a11y::name(compact("duplicate", ButtonContent::TextBlock, has_selection, &p), tr(m::CustomUploaderSettingsWindow_Duplicate)).flex_1().h(px(40.0)).child(button_icon(i::COPY, 15.0, false, has_selection, &p)).button_tip_if_enabled(has_selection, tr(m::CustomUploaderSettingsWindow_Duplicate)).when(has_selection, |d| d.on_click(cx.listener(|this, _, w, cx| this.duplicate(w, cx)))))
                            .child(sharex_ui::a11y::name(compact("export", ButtonContent::TextBlock, has_selection, &p), tr(m::CustomUploaderSettingsWindow_Export)).flex_1().h(px(40.0)).child(button_icon(i::UPLOAD, 15.0, false, has_selection, &p)).button_tip_if_enabled(has_selection, tr(m::CustomUploaderSettingsWindow_Export)).when(has_selection, |d| d.on_click(cx.listener(|this, _, w, cx| this.export(w, cx)))))
                            .child(sharex_ui::a11y::name(compact("remove", ButtonContent::TextBlock, has_selection, &p), tr(m::CustomUploaderSettingsWindow_Remove)).flex_1().h(px(40.0)).child(button_icon(i::TRASH, 15.0, false, has_selection, &p)).button_tip_if_enabled(has_selection, tr(m::CustomUploaderSettingsWindow_Remove)).when(has_selection, |d| d.on_click(cx.listener(|this, _, w, cx| this.remove(w, cx))))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(sharex_ui::a11y::name(compact("export-all", ButtonContent::Text, total > 0, &p), tr(m::CustomUploaderSettingsWindow_ExportAll)).flex_1().h(px(40.0)).child(tr(m::CustomUploaderSettingsWindow_ExportAll)).when(total > 0, |d| d.on_click(cx.listener(|this, _, w, cx| this.export_all(w, cx)))))
                            .child(sharex_ui::a11y::name(compact("clear-all", ButtonContent::Text, total > 0, &p), tr(m::CustomUploaderSettingsWindow_ClearAll)).flex_1().h(px(40.0)).child(tr(m::CustomUploaderSettingsWindow_ClearAll)).when(total > 0, |d| d.on_click(cx.listener(|this, _, w, cx| this.clear(w, cx))))),
                    )
                    // `IsVisible="{Binding IsDeveloperMode}"`.
                    .when(AppState::get(cx).config.dev_mode, |d| {
                        d.child(sharex_ui::a11y::name(compact("update-folder", ButtonContent::Text, true, &p), tr(m::CustomUploaderSettingsWindow_UpdateFolder)).w_full().h(px(40.0)).child(tr(m::CustomUploaderSettingsWindow_UpdateFolder)).on_click(cx.listener(|this, _, w, cx| this.update_folder(w, cx))))
                    }),
            )
    }

    fn key_value(&self, map: Map, title: &'static str, height: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let Some(f) = &self.fields else { return div().into_any_element() };
        let rows = match map {
            Map::Parameters => &f.parameters,
            Map::Headers => &f.headers,
            Map::Arguments => &f.arguments,
        };
        let scroll = sharex_ui::focus::keyed_scroll(&format!("kv-{title}"), window, cx);
        let mut list = div().id(SharedString::from(format!("kv-{title}"))).flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(3.0));
        let keys: Vec<String> = rows.iter().map(|(k, _)| k.read(cx).value().to_string()).collect();
        let duplicates = duplicate_keys(&keys);
        for (n, (k, v)) in rows.iter().enumerate() {
            let value_target = match map {
                Map::Parameters => SyntaxTarget::ParameterValue(n),
                Map::Headers => SyntaxTarget::HeaderValue(n),
                Map::Arguments => SyntaxTarget::ArgumentValue(n),
            };
            list = list.child(
                div()
                    .flex()
                    .gap(px(4.0))
                    // `ToolTip.Tip="{Binding Error}"`: only on a name another row has too.
                    .child(
                        div()
                            .id(SharedString::from(format!("kv-name-{title}-{n}")))
                            .flex_basis(gpui::relative(0.38))
                            .flex_grow(0.38)
                            .min_w_0()
                            .when(duplicates[n], |d| d.tip(tr(m::CustomUploaderSettingsWindow_DuplicateNamesNotAllowed)))
                            .child(dense(k, Some(tr(m::CustomUploaderKeyValueEditor_Name)), tr(m::CustomUploaderKeyValueEditor_Name), None, &p, cx)),
                    )
                    .child(div().flex_basis(gpui::relative(0.62)).flex_grow(0.62).min_w_0().child(self.syntax_dense(v, Some(tr(m::CustomUploaderKeyValueEditor_Value)), tr(m::CustomUploaderKeyValueEditor_Value), value_target, &p, cx)))
                    .child(sharex_ui::a11y::name(compact(SharedString::from(format!("kv-remove-{title}-{n}")), ButtonContent::TextBlock, true, &p), tr(m::CustomUploaderKeyValueEditor_Remove)).button_tip(tr(m::CustomUploaderKeyValueEditor_Remove)).w(px(30.0)).px_0().child(button_icon(i::TRASH, 14.0, false, true, &p)).on_click(cx.listener(move |this, _, _, cx| this.remove_row(map, n, cx)))),
            );
        }
        div()
            .h(px(height))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(sharex_ui::a11y::name(compact(SharedString::from(format!("kv-add-{title}")), ButtonContent::TextBlock, true, &p), tr(m::CustomUploaderKeyValueEditor_Add)).button_tip(tr(m::CustomUploaderKeyValueEditor_Add)).w(px(30.0)).px_0().child(button_icon(i::PLUS, 15.0, false, true, &p)).on_click(cx.listener(move |this, _, w, cx| this.add_row(map, w, cx)))),
            )
            .child(list.vertical_scroll_bar(&scroll, cx))
            .into_any_element()
    }

    /// Takes item `i` of the combo `which` and closes it.
    fn pick_combo(&mut self, which: Combo, i: usize, cx: &mut Context<Self>) {
        self.open_combo = None;
        match which {
            Combo::Method => self.edit(cx, |item| item.request_method = METHODS[i.min(4)]),
            Combo::Body => self.edit(cx, |item| item.body = BODIES[i.min(5)]),
            Combo::Default(k) => self.make_default(KINDS[k.min(4)], i, cx),
        }
    }

    /// Makes uploader `index` the default for `kind` and says so in the status line.
    fn make_default(&mut self, kind: Dest, index: usize, cx: &mut Context<Self>) {
        let Some(name) = uploaders(cx).get(index).map(|u| u.display_name()) else { return };
        set_default(&mut AppState::get_mut(cx).uploaders, kind, index as i32);
        self.status = tr(m::CustomUploaderSettingsWindow_DefaultChanged).replace("{0}", kind_name(kind)).replace("{1}", &name);
        cx.notify();
    }

    fn open_defaults(&mut self, cx: &mut Context<Self>) {
        self.open_combo = None;
        self.open_syntax_menu = None;
        self.modal = Some(Modal::Defaults);
        cx.notify();
    }

    /// The combo `which`: its closed part `trigger` with the keyboard, and its list below when open.
    #[allow(clippy::too_many_arguments)]
    fn combo_field(
        &self,
        which: Combo,
        trigger: gpui::Stateful<gpui::Div>,
        items: Vec<SharedString>,
        selected: usize,
        width: f32,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = Theme::get(cx).palette.clone();
        let open = self.open_combo == Some(which);
        let id = match which {
            Combo::Method => SharedString::from("method"),
            Combo::Body => SharedString::from("body"),
            Combo::Default(k) => SharedString::from(format!("default-combo-{k}")),
        };
        let set_open = by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.open_syntax_menu = None;
                this.open_combo = Some(which);
            } else if this.open_combo == Some(which) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let select = by_value(cx, move |this: &mut Self, i: usize, _, cx| this.pick_combo(which, i, cx));
        let keys = ComboKeys::new(open, items.clone(), Some(selected), set_open, select).enabled(enabled);
        let (trigger, list_keys) = combo::attach(id, trigger, keys, &p, window, cx);
        div().relative().child(trigger).when(open, |d| combo::with_drop_down(d, self.combo_popup(which, items, selected, width, list_keys, cx), 2))
    }

    fn combo_popup(&self, which: Combo, items: Vec<SharedString>, selected: usize, width: f32, keys: combo::ListKeys, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        // The C# combos here list plain strings (GET, POST, ...), so their items are SemiBold `TextBlock`s.
        combo_list("combo-list", items, selected, width, keys, &p, by_value(cx, move |this: &mut Self, i: usize, _, cx| this.pick_combo(which, i, cx)))
    }

    fn section(&mut self, item: &CustomUploaderItem, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let font = Theme::get(cx).font_family;
        let Some(f) = &self.fields else { return div().into_any_element() };
        let title = div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.accent_text)).child(section_title(self.section));
        let body: AnyElement = match self.section {
            0 => {
                let this_index = self.selected;
                let default_here: Vec<Dest> = this_index.map(|n| KINDS.into_iter().filter(|k| default_index(&AppState::get(cx).uploaders, *k) == n as i32).collect()).unwrap_or_default();
                let choice = |kind: Dest, cx: &mut Context<Self>| {
                    let checked = item.destination_type.contains(kind);
                    // Rust only (D270): a ticked kind says whether this uploader is its default, or offers to make it so.
                    let slot = div().flex_none().h(px(24.0)).flex().items_center();
                    let slot = match this_index {
                        Some(_) if checked && default_here.contains(&kind) => slot
                            .gap(px(4.0))
                            .text_size(px(12.0))
                            .text_color(hsla(p.accent_text))
                            .child(icon(i::STAR, 12.0, p.accent_icon))
                            .child(tr(m::CustomUploaderSettingsWindow_Default)),
                        Some(n) if checked => slot.child(
                            sharex_ui::a11y::name(compact(SharedString::from(format!("set-default-{}", kind.0)), ButtonContent::TextBlock, true, &p), format!("{}: {}", kind_name(kind), tr(m::CustomUploaderSettingsWindow_SetAsDefault)))
                                .h(px(24.0))
                                .px(px(8.0))
                                .text_size(px(12.0))
                                .child(tr(m::CustomUploaderSettingsWindow_SetAsDefault))
                                .on_click(cx.listener(move |this, _, _, cx| this.make_default(kind, n, cx))),
                        ),
                        _ => slot,
                    };
                    // A `Border.choice-card` around a left-aligned `CheckBox`, only as wide as its label (#617).
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .bg(hsla(p.background_main))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .rounded(px(4.0))
                        .px(px(9.0))
                        .py(px(7.0))
                        .font_weight(FontWeight::NORMAL)
                        .child(check_box(SharedString::from(format!("kind-{}", kind.0)), kind_name(kind), checked, true, &p, by_value(cx, move |this: &mut Self, v: bool, _, cx| this.edit(cx, |item| item.destination_type.set(kind, v)))).font_weight(FontWeight::NORMAL))
                        .child(div().flex_1())
                        .child(slot)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(card(&p).gap(px(7.0)).child(card_title(tr(m::CustomUploaderSettingsWindow_Identity), &p)).child(field_label(tr(m::CustomUploaderSettingsWindow_Name), &p)).child(dense(&f.name, Some(tr(m::CustomUploaderSettingsWindow_NamePlaceholder)), tr(m::CustomUploaderSettingsWindow_Name), None, &p, cx)))
                    .child(
                        card(&p)
                            .gap(px(8.0))
                            .child(card_title(tr(m::CustomUploaderSettingsWindow_Capabilities), &p))
                            .child(div().flex().gap(px(7.0)).child(choice(Dest::ImageUploader, cx)).child(choice(Dest::TextUploader, cx)))
                            .child(div().flex().gap(px(7.0)).child(choice(Dest::FileUploader, cx)).child(choice(Dest::URLShortener, cx)))
                            .child(div().flex().gap(px(7.0)).child(choice(Dest::URLSharingService, cx)).child(div().flex_1())),
                    )
                    .child(
                        card(&p).child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(icon(i::FILE_PATH, 20.0, p.accent_icon))
                                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).child(card_title(tr(m::CustomUploaderSettingsWindow_Endpoint), &p)).child(field_label(item.request_url.clone(), &p).overflow_hidden().whitespace_nowrap().text_ellipsis())),
                        ),
                    )
                    .into_any_element()
            }
            1 => {
                let open = self.open_combo == Some(Combo::Method);
                let method_index = METHODS.iter().position(|m| *m == item.request_method).unwrap_or(1);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        card(&p).gap(px(7.0)).child(card_title(tr(m::CustomUploaderSettingsWindow_Endpoint), &p)).child(
                            div()
                                .flex()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .w(px(120.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(field_label(tr(m::CustomUploaderSettingsWindow_Method), &p))
                                        .child(self.combo_field(
                                            Combo::Method,
                                            sharex_ui::a11y::name(combo("method", Some(item.request_method.name().into()), "", true, &p), tr(m::CustomUploaderSettingsWindow_Method)).h(px(30.0)).on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_syntax_menu = None;
                                                this.open_combo = if open { None } else { Some(Combo::Method) };
                                                cx.notify();
                                            })),
                                            METHODS.iter().map(|m| SharedString::from(m.name())).collect(),
                                            method_index,
                                            120.0,
                                            true,
                                            window,
                                            cx,
                                        )),
                                )
                                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.0)).child(field_label(tr(m::CustomUploaderSettingsWindow_RequestURL), &p)).child(self.syntax_dense(&f.request_url, None, tr(m::CustomUploaderSettingsWindow_RequestURL), SyntaxTarget::RequestUrl, &p, cx))),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().child(self.key_value(Map::Parameters, tr(m::CustomUploaderSettingsWindow_Parameters), 300.0, window, cx)))
                            .child(div().flex_1().child(self.key_value(Map::Headers, tr(m::CustomUploaderSettingsWindow_Headers), 300.0, window, cx))),
                    )
                    .into_any_element()
            }
            2 => {
                let open = self.open_combo == Some(Combo::Body);
                let body_index = BODIES.iter().position(|b| *b == item.body).unwrap_or(0);
                let arguments = matches!(item.body, CustomUploaderBody::MultipartFormData | CustomUploaderBody::FormURLEncoded);
                let data = matches!(item.body, CustomUploaderBody::JSON | CustomUploaderBody::XML);
                let json = item.body == CustomUploaderBody::JSON;
                let mut col = div().flex().flex_col().gap(px(10.0)).child(
                    card(&p).gap(px(5.0)).child(field_label(tr(m::CustomUploaderSettingsWindow_BodyType), &p)).child(
                        self.combo_field(
                            Combo::Body,
                            sharex_ui::a11y::name(combo("body", Some(body_name(item.body).into()), "", true, &p), tr(m::CustomUploaderSettingsWindow_BodyType)).h(px(30.0)).on_click(cx.listener(move |this, _, _, cx| {
                                this.open_syntax_menu = None;
                                this.open_combo = if open { None } else { Some(Combo::Body) };
                                cx.notify();
                            })),
                            BODIES.iter().map(|b| SharedString::from(body_name(*b))).collect(),
                            body_index,
                            360.0,
                            true,
                            window,
                            cx,
                        )
                        .max_w(px(360.0)),
                    ),
                );
                if arguments {
                    col = col.child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().child(self.key_value(Map::Arguments, tr(m::CustomUploaderSettingsWindow_Arguments), 330.0, window, cx)))
                            .when(item.body == CustomUploaderBody::MultipartFormData, |d| {
                                d.child(
                                    card(&p)
                                        .w(px(250.0))
                                        .gap(px(7.0))
                                        .child(card_title(tr(m::CustomUploaderSettingsWindow_UploadedFile), &p))
                                        .child(field_label(tr(m::CustomUploaderSettingsWindow_FileFormName), &p))
                                        .child(self.syntax_dense(&f.file_form_name, None, tr(m::CustomUploaderSettingsWindow_FileFormName), SyntaxTarget::FileFormName, &p, cx))
                                        .child(field_label(tr(m::CustomUploaderSettingsWindow_FileFormNameDescription), &p)),
                                )
                            }),
                    );
                } else if data {
                    let data_state = f.data.clone();
                    col = col.child(
                        card(&p)
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(card_title(tr(m::CustomUploaderSettingsWindow_RequestData), &p).flex_1())
                                    .child(self.syntax_menu_button(SyntaxTarget::BodyData, &p, cx))
                                    .child(sharex_ui::a11y::name(compact("beautify", ButtonContent::Text, true, &p), tr(m::CustomUploaderSettingsWindow_Beautify)).child(tr(m::CustomUploaderSettingsWindow_Beautify)).on_click(cx.listener(|this, _, w, cx| this.format_data(true, w, cx))))
                                    .when(json, |d| d.child(sharex_ui::a11y::name(compact("minify", ButtonContent::Text, true, &p), tr(m::CustomUploaderSettingsWindow_Minify)).child(tr(m::CustomUploaderSettingsWindow_Minify)).on_click(cx.listener(|this, _, w, cx| this.format_data(false, w, cx))))),
                            )
                            // No `VerticalContentAlignment`: ShareX's `TextBox` style centres the lines, and the box grows past its
                            // `MinHeight` with them.
                            .child({
                                let text_area = sharex_ui::text_menu::textarea(Textarea::new(&data_state).appearance(false).aria_label(tr(m::CustomUploaderSettingsWindow_RequestData)).with_size(gpui::component::Size::XSmall).text_size(px(14.0)).line_height(px(14.0 * crate::response_window::CASCADIA_MONO_LINE_HEIGHT)), &data_state).variables(self.syntax_menu(SyntaxTarget::BodyData, cx));
                                text_area_box(&data_state, VerticalContent::Center, gpui::component::Size::XSmall, false, true, &p, text_area, cx).min_h(px(300.0)).px(px(3.0)).py(px(4.0)).text_font(crate::main_window::monospace_font())
                            }),
                    );
                } else {
                    col = col.child(card(&p).p(px(32.0)).items_center().gap(px(8.0)).child(icon(i::FILE_CODE, 28.0, p.text_secondary)).child(field_label(tr(m::CustomUploaderSettingsWindow_NoAdditionalBodyFields), &p)));
                }
                col.into_any_element()
            }
            3 => {
                let syntax_test_click = cx.listener(|this, _, w, cx| this.open_syntax_test(w, cx));
                let mut row = |label: &'static str, state: &Entity<InputState>, target: SyntaxTarget| {
                    card(&p).gap(px(5.0)).child(card_title(label, &p)).child(self.syntax_dense(state, None, label, target, &p, cx))
                };
                let result_card = row(tr(m::CustomUploaderSettingsWindow_ResultURL), &f.url, SyntaxTarget::ResultUrl).child(
                    div().flex().justify_end().child(sharex_ui::a11y::name(compact("syntax-test", ButtonContent::TextBlock, true, &p), tr(m::CustomUploaderSettingsWindow_TestURLSyntaxButton)).h(px(36.0)).child(icon_label_15(|size| button_icon(i::FLASK, size, false, true, &p), tr(m::CustomUploaderSettingsWindow_TestURLSyntaxButton), font)).on_click(syntax_test_click)),
                );
                let thumb_card = row(tr(m::CustomUploaderSettingsWindow_ThumbnailURL), &f.thumbnail_url, SyntaxTarget::ThumbnailUrl);
                let del_card = row(tr(m::CustomUploaderSettingsWindow_DeletionURL), &f.deletion_url, SyntaxTarget::DeletionUrl);
                let err_card = row(tr(m::CustomUploaderSettingsWindow_ErrorMessage), &f.error_message, SyntaxTarget::ErrorMessage);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(result_card)
                    .child(thumb_card)
                    .child(del_card)
                    .child(err_card)
                    .into_any_element()
            }
            _ => {
                // Each card tests its data type with the uploader selected in the library; a type the uploader
                // doesn't declare can't be tested.
                let item = self.selected.and_then(|i| uploaders(cx).get(i).cloned());
                let mut cards = Vec::new();
                for (k, kind) in KINDS.into_iter().enumerate() {
                    let enabled = !self.testing && item.as_ref().is_some_and(|u| u.destination_type.contains(kind));
                    cards.push(
                        card(&p)
                            .flex_1()
                            .flex_basis(px(0.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon(kind_icon(kind), 18.0, p.accent_icon))
                                    .child(card_title(kind_name(kind), &p))
                                    .child(div().flex_1())
                                    .child(sharex_ui::a11y::name(compact(SharedString::from(format!("test-{k}")), ButtonContent::Primary, enabled, &p), tr(m::CustomUploaderSettingsWindow_Test)).h(px(40.0)).child(tr(m::CustomUploaderSettingsWindow_Test)).when(enabled, |d| d.on_click(cx.listener(move |this, _, w, cx| this.test(kind, w, cx))))),
                            )
                            .into_any_element(),
                    );
                }
                let mut grid = div().flex().flex_col().gap(px(8.0));
                let mut it = cards.into_iter();
                while let Some(a) = it.next() {
                    let b = it.next().unwrap_or_else(|| div().flex_1().flex_basis(px(0.0)).into_any_element());
                    grid = grid.child(div().flex().gap(px(8.0)).child(a).child(b));
                }
                grid.into_any_element()
            }
        };
        let scroll = sharex_ui::focus::keyed_scroll("section", window, cx);
        sharex_ui::focus::scroll_viewer(div(), &scroll).id("section").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).pr(px(4.0)).flex().flex_col().gap(px(10.0)).child(title).child(body).vertical_scroll_bar(&scroll, cx).into_any_element()
    }

    /// Beautify or minify the JSON or XML request data.
    fn format_data(&mut self, pretty: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.fields else { return };
        let state = f.data.clone();
        let text = state.read(cx).value().to_string();
        let Some(body) = self.selected.and_then(|i| AppState::get(cx).uploaders.custom_uploaders_list.get(i)).map(|u| u.body) else { return };
        match format_body(body, &text, pretty) {
            Ok(Some(out)) => {
                state.set_text(out, window, cx);
                self.apply(cx);
            }
            Ok(None) => {}
            Err(e) => {
                self.status = e;
                cx.notify();
            }
        }
    }

    fn syntax_menu_button(&self, target: SyntaxTarget, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let open_menu = self.open_syntax_menu.as_ref().and_then(|(open, menu)| (open == &target).then(|| menu.clone()));
        let is_open = open_menu.is_some();
        let toggle_target = target.clone();
        let icon_fg = if is_open { p.accent_foreground } else { p.accent_icon };
        let chevron_fg = if is_open { p.accent_foreground } else { p.text_secondary };
        // Named after its tooltip.
        let label = syntax_button_label();
        let button = sharex_ui::a11y::name(compact(target.button_id(), if is_open { ButtonContent::Primary } else { ButtonContent::TextBlock }, true, p), label)
            .px(px(7.0))
            .gap(px(4.0))
            .cursor_pointer()
            .button_tip(label)
            .child(icon(i::BRACES, 14.0, icon_fg))
            .child(icon(i::CHEVRON_DOWN, 10.0, chevron_fg))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_syntax_menu(toggle_target.clone(), window, cx);
            }));
        div()
            .relative()
            .flex_none()
            .child(button)
            .when_some(open_menu, |d, menu| {
                d.child(
                    div().absolute().top(px(32.0)).right_0().child(
                        sharex_ui::dismiss::popup(gpui::anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3),
                    ),
                )
            })
            .into_any_element()
    }

    fn syntax_dense(&self, state: &Entity<InputState>, mark: Option<&'static str>, name: &'static str, target: SyntaxTarget, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(div().flex_1().min_w_0().child(dense(state, mark, name, Some(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), name), state).variables(self.syntax_menu(target.clone(), cx))), p, cx)))
            .child(self.syntax_menu_button(target, p, cx))
            .into_any_element()
    }

    fn modal_view(&mut self, syntax_scroll: &gpui::ScrollHandle, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = Theme::get(cx).palette.clone();
        let close = cx.listener(|this, _, _, cx| {
            this.modal = None;
            this.open_syntax_menu = None;
            cx.notify();
        });
        let header = |icon_key: &'static str, title: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(icon(icon_key, 21.0, p.accent_icon))
                // The title's `StackPanel` stretches to the row, so its text sits at the top of the 30px row.
                .child(div().flex_1().self_start().text_size(px(19.0)).font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.to_string())))
                .child(sharex_ui::controls::IconButton::new("close-modal", i::CLOSE).size(32.0).height(30.0).icon_size(16.0).tooltip(tr(m::CustomUploaderSettingsWindow_Close)).on_click(move |e, w, cx| close(e, w, cx)))
        };
        let close_button = cx.listener(|this, _, _, cx| {
            this.modal = None;
            this.open_syntax_menu = None;
            cx.notify();
        });
        // A label with its box under it (`StackPanel Spacing="4"`).
        let group = |label: &str, body: AnyElement| div().flex().flex_col().gap(px(SYNTAX_TEST_LABEL_GAP)).child(card_title(SharedString::from(label.to_string()), &p)).child(body);
        // `TextBox.dense syntax-input` (padding 7,4) holding a multi-line box: the extra-small textarea pads its text 4
        // left and right and 0 above and below, so 3 more makes the 7.
        let text_area = |state: &Entity<TextareaState>, height: f32, cx: &App| {
            text_box_for(&gpui::Focusable::focus_handle(state, cx), true, &p).h(px(height)).items_start().px(px(3.0)).py(px(4.0)).text_font(crate::main_window::monospace_font())
        };
        let mono = |t: Textarea| t.with_size(gpui::component::Size::XSmall).text_size(px(14.0)).line_height(px(14.0 * crate::response_window::CASCADIA_MONO_LINE_HEIGHT)).h_full();
        let content: AnyElement = match self.modal.as_ref()? {
            // A `Grid` of the header, a `ScrollViewer` and the Close button (`RowSpacing="12"`); the scroll viewer's
            // `StackPanel` (`Spacing="10"`, right margin 4) holds the three groups.
            Modal::SyntaxTest { response, syntax, result, .. } => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(SYNTAX_TEST_ROW_GAP))
                .child(header(i::FLASK, tr(m::CustomUploaderSettingsWindow_TestURLSyntax)))
                .child(
                    div().id("syntax-test-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(syntax_scroll).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SYNTAX_TEST_GROUP_GAP))
                            .mr(px(SYNTAX_TEST_SCROLL_MARGIN))
                            .child(group(
                                tr(m::CustomUploaderSettingsWindow_ResponseText),
                                text_area(response, 230.0, cx)
                                    .child(sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(mono(Textarea::new(response).appearance(false).aria_label(tr(m::CustomUploaderSettingsWindow_ResponseText))), response).variables(self.syntax_menu(SyntaxTarget::SyntaxTestResponse, cx))))
                                    .into_any_element(),
                            ))
                            // A plain `TextBox` with the output variables on a right-click: no menu button.
                            .child(group(
                                tr(m::CustomUploaderSettingsWindow_URLSyntax),
                                dense(syntax, None, tr(m::CustomUploaderSettingsWindow_URLSyntax), Some(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(syntax), tr(m::CustomUploaderSettingsWindow_URLSyntax)), syntax).variables(self.syntax_menu(SyntaxTarget::SyntaxTest, cx))), &p, cx).into_any_element(),
                            ))
                            // 90 high and read-only: it takes the focus, with the focused border, and its text can be
                            // selected and copied.
                            .child(group(
                                tr(m::CustomUploaderSettingsWindow_Result),
                                text_area(result, 90.0, cx)
                                    .child(sharex_ui::text_area::clipped_wrapping(gpui::component::Size::XSmall, result, sharex_ui::text_menu::textarea(mono(Textarea::new(result).appearance(false).aria_label(tr(m::CustomUploaderSettingsWindow_Result)).readonly(true)), result).variables(self.syntax_menu(SyntaxTarget::SyntaxTestResult, cx)), cx))
                                    .into_any_element(),
                            )),
                    )
                    .vertical_scroll_bar(syntax_scroll, cx),
                )
                // `Button.compact`, `MinWidth="84"`, right-aligned; ShareX's `Button` style makes it 40 high.
                .child(
                    div().flex().justify_end().child(
                        compact("syntax-test-close", ButtonContent::Text, true, &p)
                            .h(px(40.0))
                            .min_w(px(SYNTAX_TEST_CLOSE_MIN_WIDTH))
                            .child(tr(m::CustomUploaderSettingsWindow_Close))
                            .on_click(move |e, w, cx| close_button(e, w, cx)),
                    ),
                )
                .into_any_element(),
            // Rust only (D270): a kind per row, its icon and name and the combo of the uploader it uses, as the Test
            // section's cards; the description under the title and a Close button as the syntax test's.
            Modal::Defaults => {
                let config = &AppState::get(cx).uploaders;
                let names: Vec<SharedString> = config.custom_uploaders_list.iter().map(|u| SharedString::from(u.display_name())).collect();
                let selected: Vec<usize> = KINDS.iter().map(|k| usize::try_from(default_index(config, *k)).unwrap_or(0)).collect();
                let mut rows = div().flex().flex_col().gap(px(8.0));
                for (k, kind) in KINDS.into_iter().enumerate() {
                    let open = self.open_combo == Some(Combo::Default(k));
                    let current = names.get(selected[k]).cloned();
                    let trigger = sharex_ui::a11y::name(combo(SharedString::from(format!("default-combo-{k}")), current, "", !names.is_empty(), &p), kind_name(kind))
                        .h(px(30.0))
                        .w_full()
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_combo = if open { None } else { Some(Combo::Default(k)) };
                            cx.notify();
                        }));
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(DEFAULTS_COLUMN_GAP))
                            .child(div().w(px(DEFAULTS_LABEL_WIDTH)).flex_none().flex().items_center().gap(px(8.0)).child(icon(kind_icon(kind), 18.0, p.accent_icon)).child(card_title(kind_name(kind), &p)))
                            .child(div().flex_1().min_w_0().child(self.combo_field(Combo::Default(k), trigger, names.clone(), selected[k], DEFAULTS_COMBO_WIDTH, !names.is_empty(), window, cx))),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SYNTAX_TEST_ROW_GAP))
                    .child(header(i::STAR, tr(m::CustomUploaderSettingsWindow_DefaultUploaders)))
                    .child(field_label(tr(m::CustomUploaderSettingsWindow_DefaultUploadersDescription), &p))
                    .child(rows)
                    .child(
                        div().flex().justify_end().child(
                            compact("defaults-close", ButtonContent::Text, true, &p)
                                .h(px(40.0))
                                .min_w(px(SYNTAX_TEST_CLOSE_MIN_WIDTH))
                                .child(tr(m::CustomUploaderSettingsWindow_Close))
                                .on_click(move |e, w, cx| close_button(e, w, cx)),
                        ),
                    )
                    .into_any_element()
            }
        };
        // `Border.card`, at most 600 high, padding 16: 720 wide for the syntax test.
        let width = match self.modal {
            Some(Modal::Defaults) => DEFAULTS_WIDTH,
            _ => 720.0,
        };
        let panel = card(&p).w(px(width)).max_h(px(SYNTAX_TEST_MAX_HEIGHT)).p(px(16.0)).child(content);
        Some(sharex_ui::dialog::modal(panel, &p, |_, _| {}).into_any_element())
    }
}

impl Render for CustomUploaderSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let item = self.selected.and_then(|i| uploaders(cx).get(i).cloned());
        let library = self.library(window, cx);
        let mut editor = div().flex_1().min_w_0().h_full().pt(px(12.0)).px(px(16.0)).pb(px(10.0)).flex().flex_col().gap(px(10.0));
        match &item {
            Some(item) => {
                // A `ListBox` of section headers: one tab stop whose Left and Right keys switch sections.
                let focus = sharex_ui::focus::list_focus("uploader-sections", window, cx);
                let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
                let active = Some(self.section);
                let view = cx.entity().downgrade();
                let select = move |n: usize, _: &mut Window, cx: &mut gpui::App| {
                    let _ = view.update(cx, |this, cx| {
                        this.section = n;
                        this.open_combo = None;
                        this.open_syntax_menu = None;
                        cx.notify();
                    });
                };
                let tabs = sharex_ui::a11y::list_box(div().id("uploader-sections"), SECTIONS.len());
                let pointer = sharex_ui::list_item::pointer("uploader-sections", |k| k.parse().is_ok_and(|n: usize| n < SECTIONS.len()), window, cx);
                let mut tabs = sharex_ui::focus::list_keys(tabs, &focus, SECTIONS.len(), active, sharex_ui::focus::ListKind::Horizontal, select).flex().gap(px(3.0)).child(sharex_ui::list_item::exit_tracker(&pointer));
                for (n, icon_key) in SECTIONS.iter().enumerate() {
                    let selected = self.section == n;
                    let focus = focus.clone();
                    let fg = if selected { p.accent_foreground } else { p.text };
                    tabs = tabs.child(
                        sharex_ui::a11y::OptionA11y::new(section_title(n), n, selected, focus.is_focused(window) && selected)
                            .apply(div().id(("tab", n))).map(sharex_ui::focus::list_item)
                            .relative()
                            .px(px(11.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .text_color(hsla(fg))
                            .when(selected, |d| d.bg(accent_gradient(&p)))
                            .map(|d| sharex_ui::list_item::hover_fill(d, n.to_string().into(), (!selected).then_some(p.control_background_hover), &pointer, window, cx))
                            // `StackPanel Orientation="Horizontal" Spacing="6"`: an `IconPresenter FontSize="15"` and a
                            // `TextBlock`, laid out as Avalonia rounds them (#1116).
                            .child(sharex_ui::fields::icon_label_sized(
                                15.0,
                                sharex_ui::form::text_block_line_scaled(sharex_ui::fields::BUTTON_FONT_SIZE),
                                6.0,
                                |size| icon(icon_key, size, sharex_ui::controls::list_item_icon_color(selected, &p)),
                                sharex_ui::rounded_text::rounded_text(section_title(n)),
                            ))
                            .when(ring && selected, |d| d.child(sharex_ui::combo::focus_ring(&p)))
                            .map(|d| {
                                let view = cx.entity().downgrade();
                                sharex_ui::focus::select_on_press(d, &focus, n, active, move |_, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.section = n;
                                        this.open_combo = None;
                                        this.open_syntax_menu = None;
                                        cx.notify();
                                    });
                                })
                            }),
                    );
                }
                editor = editor
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().size(px(42.0)).rounded(px(6.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(i::BRACES, 21.0, p.accent_icon)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.display_name()))
                                    .child(field_label(sharex_uploaders::url::host_name(&item.request_url), &p)),
                            ),
                    )
                    .child(div().bg(hsla(p.background_toolbar)).rounded(px(6.0)).p(px(4.0)).child(tabs))
                    .child(self.section(item, window, cx));
            }
            None => {
                editor = editor.child(
                    card(&p).flex_1().items_center().justify_center().gap(px(10.0)).child(icon(i::BRACES, 34.0, p.text_secondary)).child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(tr(m::CustomUploaderSettingsWindow_SelectUploaderToEdit))),
                );
            }
        }
        editor = editor.child(
            div()
                .scaled_border_t(1.0)
                .border_color(hsla(p.border))
                .pt(px(8.0))
                .px(px(2.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(icon(i::CIRCLE_CHECK, 14.0, p.accent_icon))
                .child(field_label(self.status.clone(), &p).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text))),
        );
        let syntax_scroll = sharex_ui::focus::keyed_scroll("syntax-test-scroll", window, cx);
        let modal = self.modal_view(&syntax_scroll, window, cx);
        div()
            .id("custom-uploader-settings")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // `OnWindowKeyDown`: Escape closes an open list, then the syntax test, then the window.
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                use sharex_ui::escape::{self, Escape};
                let popup_open = this.open_combo.is_some() || this.open_syntax_menu.is_some();
                match escape::route(&e.keystroke.key, escape::blocked(window, cx), popup_open, this.modal.is_some()) {
                    Escape::ClosePopup => {
                        this.open_combo = None;
                        this.open_syntax_menu = None;
                        cx.notify();
                    }
                    // `CloseSyntaxTest`, as the dialog's close button.
                    Escape::CloseModal => {
                        this.modal = None;
                        this.open_syntax_menu = None;
                        cx.notify();
                    }
                    Escape::CloseWindow => escape::close_window(window, cx, closing),
                    Escape::Ignore => return,
                }
                cx.stop_propagation();
            }))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .flex()
            // Before the body: deferred layers of the same priority stack in the order they are laid out, so the open
            // list or menu in the body stays above the layer that closes it.
            .when(self.open_combo.is_some() || self.open_syntax_menu.is_some(), |d| {
                let e = cx.entity().downgrade();
                // A syntax menu is a `ContextMenu`, which lets the press through; a combo box's drop-down doesn't.
                let kind = if self.open_syntax_menu.is_some() { sharex_ui::dismiss::Kind::ContextMenu } else { sharex_ui::dismiss::Kind::Popup };
                d.child(dismiss_layer(kind, move |_, cx| {
                    let _ = e.update(cx, |v, cx| {
                        v.open_combo = None;
                        v.open_syntax_menu = None;
                        cx.notify();
                    });
                }))
            })
            .child(library)
            .child(editor)
            .children(modal)
            // A message box over the window, where the system does not disable it: the window takes no clicks.
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                let files: Vec<PathBuf> = paths.paths().iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sxcu"))).cloned().collect();
                this.import_paths(files, window, cx);
            }))
    }
}

/// `UpdateFolder`: reads each `.sxcu` file at the top of `dir` and writes it back as ShareX exports it now. Files that
/// cannot be read or written are skipped. Returns how many were written.
fn update_folder(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sxcu")))
        .filter(|p| match std::fs::read_to_string(p).map_err(anyhow::Error::from).and_then(|t| CustomUploaderItem::from_json(&t)) {
            Ok(item) => std::fs::write(p, item.to_json()).inspect_err(|e| log::error!("{}: {e}", p.display())).is_ok(),
            Err(e) => {
                log::error!("{}: {e}", p.display());
                false
            }
        })
        .count()
}

/// `name`, or `name (2)`, `name (3)` and so on when an earlier file of the same export took it, ignoring case as the
/// file systems that matter do: two uploaders with the same name would otherwise end up in one file.
fn unique_file_name(name: &str, taken: &mut std::collections::HashSet<String>) -> String {
    let (stem, ext) = name.rsplit_once('.').map_or((name, ""), |(s, e)| (s, e));
    let mut candidate = name.to_string();
    let mut n = 2;
    while !taken.insert(candidate.to_lowercase()) {
        candidate = if ext.is_empty() { format!("{stem} ({n})") } else { format!("{stem} ({n}).{ext}") };
        n += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_of_two_rows_with_one_name_counts() {
        let rows = |pairs: &[(&str, &str)]| rows_to_map(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(rows(&[("a", "1"), (" ", "x"), ("a", ""), ("b", "2")]), IndexMap::from([("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string())]));
    }

    #[test]
    fn request_data_is_laid_out_by_its_kind() {
        assert_eq!(format_body(CustomUploaderBody::JSON, r#"{ "a": 1 }"#, false), Ok(Some(r#"{"a":1}"#.into())));
        assert!(format_body(CustomUploaderBody::JSON, r#"{"a":1}"#, true).unwrap().unwrap().contains("\n"));
        assert!(format_body(CustomUploaderBody::XML, "<a><b/></a>", true).unwrap().unwrap().contains("\n"));
        assert_eq!(format_body(CustomUploaderBody::JSON, "  ", true), Ok(None));
        assert!(format_body(CustomUploaderBody::JSON, "<a/>", true).is_err());
    }

    #[test]
    fn export_all_gives_uploaders_with_the_same_name_their_own_files() {
        let mut taken = std::collections::HashSet::new();
        let names: Vec<String> = ["Name.sxcu", "name.sxcu", "Imgur.sxcu", "Name.sxcu"].iter().map(|n| unique_file_name(n, &mut taken)).collect();
        assert_eq!(names, ["Name.sxcu", "name (2).sxcu", "Imgur.sxcu", "Name (3).sxcu"]);
    }

    /// [A, B, C] with A removed: a kind that used A uses the last one (C), as in C#; one that used C still does.
    #[test]
    fn removing_a_selected_uploader_selects_the_last_one() {
        assert_eq!(fix_selection(0, 0, 1), 1);
        assert_eq!(fix_selection(2, 0, 1), 1);
        assert_eq!(fix_selection(0, 1, 1), 0);
    }

    #[test]
    fn update_folder_rewrites_only_the_readable_sxcu_files() {
        let dir = sharex_test_support::temp_dir("update-folder");
        // A 13.0 file: the query moves to `Parameters` and `$json:url$` becomes `{json:url}`.
        std::fs::write(dir.join("old.SXCU"), r#"{"Version":"13.0.0","Name":"Old","DestinationType":"ImageUploader","RequestURL":"https://example.com/upload?key=1","URL":"$json:url$"}"#).unwrap();
        std::fs::write(dir.join("broken.sxcu"), "not json").unwrap();
        std::fs::write(dir.join("other.json"), "{}").unwrap();
        assert_eq!(update_folder(&dir), 1);
        let updated = CustomUploaderItem::from_json(&std::fs::read_to_string(dir.join("old.SXCU")).unwrap()).unwrap();
        assert_eq!(updated.request_url, "https://example.com/upload");
        assert_eq!(updated.parameters.as_ref().and_then(|p| p.get("key")).map(String::as_str), Some("1"));
        assert_eq!(updated.url, "{json:url}");
        assert_eq!(updated.version, sharex_core::settings::SHAREX_VERSION);
        assert_eq!(std::fs::read_to_string(dir.join("other.json")).unwrap(), "{}");
        assert_eq!(std::fs::read_to_string(dir.join("broken.sxcu")).unwrap(), "not json");
        assert_eq!(update_folder(&dir.join("missing")), 0);
    }

    #[test]
    fn duplicate_names_are_marked_on_every_row_that_has_them() {
        let keys: Vec<String> = ["a", "b", "a", "", "", "A", "b "].iter().map(|k| k.to_string()).collect();
        // Case and spaces count, and empty names are never duplicates.
        assert_eq!(duplicate_keys(&keys), [true, false, true, false, false, false, false]);
        assert!(duplicate_keys(&[]).is_empty());
    }

    fn uploader(kinds: &[Dest]) -> CustomUploaderItem {
        let mut item = CustomUploaderItem::default();
        for k in KINDS {
            item.destination_type.set(k, kinds.contains(&k));
        }
        item
    }

    #[test]
    fn each_kind_reads_and_writes_its_own_default() {
        let mut config = sharex_uploaders::UploadersConfig::default();
        for (n, kind) in KINDS.into_iter().enumerate() {
            set_default(&mut config, kind, n as i32 + 10);
        }
        assert_eq!(
            [config.custom_image_uploader_selected, config.custom_text_uploader_selected, config.custom_file_uploader_selected, config.custom_url_shortener_selected, config.custom_url_sharing_service_selected],
            [10, 11, 12, 13, 14]
        );
        assert_eq!(KINDS.map(|k| default_index(&config, k)), [10, 11, 12, 13, 14]);
    }

    /// D270: an uploader is tagged with the kinds that use it and that it can upload, not every kind that points at it.
    #[test]
    fn the_library_tags_an_uploader_only_with_the_kinds_it_is_default_for_and_can_upload() {
        let mut config = sharex_uploaders::UploadersConfig::default();
        config.custom_uploaders_list = vec![uploader(&[Dest::ImageUploader, Dest::FileUploader]), uploader(&[Dest::ImageUploader, Dest::TextUploader, Dest::URLShortener])];
        // Every kind starts at uploader 0, which declares only Image and File.
        assert_eq!(default_kinds(&config, 0), vec![Dest::ImageUploader, Dest::FileUploader]);
        assert_eq!(default_kinds(&config, 1), Vec::<Dest>::new());
        set_default(&mut config, Dest::ImageUploader, 1);
        set_default(&mut config, Dest::TextUploader, 1);
        assert_eq!(default_kinds(&config, 0), vec![Dest::FileUploader]);
        assert_eq!(default_kinds(&config, 1), vec![Dest::ImageUploader, Dest::TextUploader]);
        assert_eq!(default_kinds(&config, 2), Vec::<Dest>::new(), "no such uploader");
        assert_eq!(default_for_text(&default_kinds(&config, 1)).as_deref(), Some("Default for: Image uploader, Text uploader"));
        assert_eq!(default_for_text(&[]), None);
    }

    #[test]
    fn the_window_opens_on_the_image_uploader() {
        assert_eq!(initial_selection(3, 0), Some(0));
        assert_eq!(initial_selection(3, 2), Some(2));
        assert_eq!(initial_selection(3, 7), Some(2), "kept in range");
        assert_eq!(initial_selection(3, -1), Some(0));
        assert_eq!(initial_selection(0, 0), None);
    }

    #[test]
    fn the_syntax_button_takes_its_label_from_the_string_table() {
        // English is the fallback of every language, so the key is never empty.
        assert_eq!(syntax_button_label(), "Insert syntax token");
    }

    #[test]
    fn the_syntax_test_starts_with_the_example_response_before_any_test() {
        let info = syntax_test_response(None);
        assert_eq!(info.url, "https://example.com/upload");
        assert_eq!(syntax_test_result(&info, &syntax_test_expression("")), "https://example.com/image.png");
    }

    #[test]
    fn the_syntax_test_starts_with_the_last_test_response() {
        let last = ResponseInfo {
            status: 201,
            url: "http://127.0.0.1:9/short".into(),
            headers: vec![("Location".into(), "https://x/y".into())],
            text: "{\"url\":\"https://s.example/a\"}".into(),
            bytes: b"{}".to_vec(),
            ..Default::default()
        };
        let info = syntax_test_response(Some(&last));
        assert_eq!((info.status, info.url.as_str(), info.text.as_str()), (201, "http://127.0.0.1:9/short", last.text.as_str()));
        assert_eq!(syntax_test_result(&info, "{json:url}"), "https://s.example/a");
        assert_eq!(syntax_test_result(&info, "{responseurl}"), "http://127.0.0.1:9/short");
        assert_eq!(syntax_test_result(&info, "{header:Location}"), "https://x/y");
    }

    #[test]
    fn the_syntax_test_parses_the_uploader_url_with_the_example_file_name() {
        assert_eq!(syntax_test_expression("{json:url}"), "{json:url}");
        assert_eq!(syntax_test_result(&syntax_test_response(None), "{filename}"), "example.png");
        assert_eq!(syntax_test_result(&syntax_test_response(None), ""), "");
    }

    /// Each item's label, gesture text and tooltip.
    fn token_items(set: SyntaxTokenSet, descriptions: Descriptions) -> Vec<(String, Option<String>, Option<String>)> {
        token_entries(set, descriptions, |_, _| {})
            .iter()
            .map(|e| match e {
                FlyoutEntry::Item(i) => (i.label.to_string(), i.gesture.as_ref().map(|g| g.to_string()), i.tooltip.as_deref().map(|t| t.to_string())),
                _ => panic!("only items"),
            })
            .collect()
    }

    // A syntax box's right-click menu is C#'s `AttachSyntaxMenu`: each item shows only its token, with its description
    // as the item's tooltip (#1104).
    #[test]
    fn a_right_click_lists_each_token_with_its_description_as_its_tooltip() {
        for set in [SyntaxTokenSet::Input, SyntaxTokenSet::Output] {
            let expected: Vec<_> = syntax_tokens(set).iter().map(|t| (t.token.to_string(), None, Some(tr(t.description).to_string()))).collect();
            assert_eq!(token_items(set, Descriptions::Tooltip), expected);
        }
    }

    // The box's button (not in C#, #844) lists the same tokens with each description beside its token.
    #[test]
    fn the_syntax_button_lists_each_token_with_its_description_beside_it() {
        for set in [SyntaxTokenSet::Input, SyntaxTokenSet::Output] {
            let expected: Vec<_> = syntax_tokens(set).iter().map(|t| (t.token.to_string(), Some(tr(t.description).to_string()), None)).collect();
            assert_eq!(token_items(set, Descriptions::Beside), expected);
        }
    }

    /// Replaces `range` (clamped to valid UTF-8 boundaries in `text`) with `token`,
    /// returning the updated text and the new caret byte offset after the inserted token.
    fn insert_token_in_text(text: &str, range: std::ops::Range<usize>, token: &str) -> (String, usize) {
        let clamp = |idx: usize| -> usize {
            let mut i = idx.min(text.len());
            while i > 0 && !text.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let start = clamp(range.start.min(range.end));
        let end = clamp(range.start.max(range.end)).max(start);
        let mut out = String::with_capacity(text.len() - (end - start) + token.len());
        out.push_str(&text[..start]);
        out.push_str(token);
        out.push_str(&text[end..]);
        (out, start + token.len())
    }

    #[test]
    fn request_and_response_token_lists_match_legacy() {
        let input: Vec<&str> = syntax_tokens(SyntaxTokenSet::Input).iter().map(|t| t.token).collect();
        assert_eq!(
            input,
            vec![
                "{input}",
                "{filename}",
                "{random:input1|input2}",
                "{select:input1|input2}",
                "{inputbox:title|default_value}",
                "{base64:input}",
            ]
        );

        let output: Vec<&str> = syntax_tokens(SyntaxTokenSet::Output).iter().map(|t| t.token).collect();
        assert_eq!(
            output,
            vec![
                "{response}",
                "{responseurl}",
                "{header:header_name}",
                "{json:path}",
                "{xml:path}",
                "{regex:pattern|group}",
                "{filename}",
                "{random:input1|input2}",
                "{select:input1|input2}",
                "{inputbox:title|default_value}",
                "{outputbox:title|text}",
                "{base64:input}",
            ]
        );

        for set in [SyntaxTokenSet::Input, SyntaxTokenSet::Output] {
            for entry in syntax_tokens(set) {
                assert!(!tr(entry.description).is_empty(), "missing description for {}", entry.token);
            }
        }
    }

    #[test]
    fn syntax_targets_select_expected_token_sets_and_unique_ids() {
        let input_targets = [
            SyntaxTarget::RequestUrl,
            SyntaxTarget::ParameterValue(0),
            SyntaxTarget::HeaderValue(0),
            SyntaxTarget::ArgumentValue(0),
            SyntaxTarget::FileFormName,
            SyntaxTarget::BodyData,
            SyntaxTarget::SyntaxTestResponse,
            SyntaxTarget::SyntaxTestResult,
        ];
        let output_targets = [
            SyntaxTarget::ResultUrl,
            SyntaxTarget::ThumbnailUrl,
            SyntaxTarget::DeletionUrl,
            SyntaxTarget::ErrorMessage,
            SyntaxTarget::SyntaxTest,
        ];

        for target in &input_targets {
            assert_eq!(target.token_set(), SyntaxTokenSet::Input);
        }
        for target in &output_targets {
            assert_eq!(target.token_set(), SyntaxTokenSet::Output);
        }

        let ids: std::collections::HashSet<SharedString> = input_targets.iter().chain(output_targets.iter()).map(|t| t.button_id()).collect();
        assert_eq!(ids.len(), input_targets.len() + output_targets.len());
    }

    #[test]
    fn insert_token_in_text_inserts_replaces_and_clamps() {
        // Insert at start, middle, and end.
        assert_eq!(insert_token_in_text("https://example.com/", 0..0, "{input}"), ("{input}https://example.com/".to_string(), 7));
        assert_eq!(insert_token_in_text("https://example.com/?q=", 23..23, "{input}"), ("https://example.com/?q={input}".to_string(), 30));
        assert_eq!(insert_token_in_text("https:///path", 8..8, "{json:host}"), ("https://{json:host}/path".to_string(), 19));

        // Replace selected range and reversed selection range (a backwards drag can produce
        // end < start; the helper is expected to normalise it).
        assert_eq!(insert_token_in_text("https://example.com/OLD/img", 20..23, "{json:id}"), ("https://example.com/{json:id}/img".to_string(), 29));
        let reversed_start = 23;
        let reversed_end = 20;
        assert_eq!(insert_token_in_text("https://example.com/OLD/img", reversed_start..reversed_end, "{json:id}"), ("https://example.com/{json:id}/img".to_string(), 29));

        // Clamp out-of-bounds and mid-UTF-8 byte offsets safely.
        assert_eq!(insert_token_in_text("abc", 10..20, "{response}"), ("abc{response}".to_string(), 13));
        assert_eq!(insert_token_in_text("aéb", 2..3, "{xml:url}"), ("a{xml:url}b".to_string(), 10));
        assert_eq!(insert_token_in_text("aéb", 2..2, "{xml:url}"), ("a{xml:url}éb".to_string(), 10));
    }
}

#[cfg(test)]
mod message_box_tests {
    use super::*;
    use crate::message_box::{Buttons, Icon};

    #[test]
    fn clearing_asks_a_yes_no_question() {
        let mb = clear_box();
        assert_eq!((mb.buttons, mb.icon, mb.default_index()), (Buttons::YesNo, Icon::Question, 0));
        assert_eq!(mb.caption, tr(m::CustomUploaderSettingsWindow_ConfirmationTitle));
        assert_eq!(mb.text, tr(m::CustomUploaderSettingsWindow_ClearConfirmation));
    }

    /// A text uploader's test sends what the Text upload dialog gave back; an empty text cancels it (#1597).
    #[test]
    fn a_text_test_sends_the_text_of_the_dialog() {
        let (data, file_name, input) = test_sample(Dest::TextUploader, Some("edited".into())).unwrap();
        assert_eq!((data.as_ref().and_then(|d| d.as_bytes()), file_name, input.as_str()), (Some(b"edited".as_slice()), "Test.txt", "edited"));
        assert!(test_sample(Dest::TextUploader, Some(String::new())).is_none());

        let (data, file_name, input) = test_sample(Dest::ImageUploader, None).unwrap();
        assert!(data.is_some_and(|d| d.as_bytes().is_some_and(|b| b.starts_with(b"\x89PNG"))));
        assert_eq!((file_name, input.as_str()), ("Test.png", ""));
        let (data, _, input) = test_sample(Dest::URLShortener, None).unwrap();
        assert!(data.is_none());
        assert_eq!(input, "https://getsharex.com");
    }

    #[test]
    fn test_button_refuses_when_disable_upload_setting_or_policy_is_on() {
        for (policy, setting, should_allow) in [(false, true, false), (true, false, false), (false, false, true)] {
            crate::upload::with_disable_upload_policy_for_test(policy, || {
                let dir = sharex_test_support::temp_path(format!("custom-uploader-disable-{policy}-{setting}"));
                let mut state = AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true });
                state.config.disable_upload = setting;
                state.uploaders.custom_uploaders_list.push(CustomUploaderItem {
                    name: "TestHost".into(),
                    destination_type: Dest::ImageUploader,
                    request_url: "https://example.invalid/upload".into(),
                    ..Default::default()
                });
                let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
                sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
                    cx.set_global(state);
                    crate::theme::apply(cx);
                    sharex_l10n::set_language("en");

                    let prepared = CustomUploaderSettings::prepare_test(false, Some(0), cx);
                    assert_eq!(prepared.is_some(), should_allow, "policy={policy} setting={setting}");
                });

                let expected: &[&str] = if should_allow { &[] } else { &["ShareX"] };
                assert_eq!(opened_titles.borrow().as_slice(), expected, "policy={policy} setting={setting}");
            });
        }
    }
}
