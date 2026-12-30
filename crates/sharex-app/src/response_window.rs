//! Upload response inspection window (`ShareX.UploadersLib/Presentation/Response/ResponseWindow.axaml`):
//! singleton 820x600 window displaying Result URLs/errors, HTTP Response info (status, URL, headers, body),
//! and editable Response text with JSON and XML pretty-formatting.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::component::Sizable as _;
use gpui::component::input::{Textarea, TextareaState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight,
    Global, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Window, WindowHandle,
};
use sharex_icons::app as i;
use sharex_l10n::{tr, uploaders as u};
use sharex_theme::Palette;
use sharex_ui::controls::button_frame;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use sharex_uploaders::http::ResponseInfo;
use sharex_uploaders::UploadResult;
use crate::dialog_style::line_box;
use sharex_ui::text_undo::SetText as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Result,
    ResponseInfo,
    ResponseText,
}

impl Section {
    const ALL: [Self; 3] = [Self::Result, Self::ResponseInfo, Self::ResponseText];

    fn index(self) -> usize {
        match self {
            Self::Result => 0,
            Self::ResponseInfo => 1,
            Self::ResponseText => 2,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Result => i::CIRCLE_CHECK,
            Self::ResponseInfo => i::INFO,
            Self::ResponseText => i::CODE,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Result => tr(u::ResponseWindow_Result),
            Self::ResponseInfo => tr(u::ResponseWindow_Response_info),
            Self::ResponseText => tr(u::ResponseWindow_Response_text),
        }
    }
}

/// The single open response window (`ResponseWindow._instance`).
#[derive(Default)]
struct OpenResponseWindow(Option<WindowHandle<ResponseWindow>>);
impl Global for OpenResponseWindow {}

pub struct ResponseWindow {
    result: UploadResult,
    section: Section,
    result_text: Entity<TextareaState>,
    response_info_text: Entity<TextareaState>,
    response_text: Entity<TextareaState>,
    format_error: Option<String>,
    focus: FocusHandle,
}

/// Opens the singleton Response window (or updates and activates it if already open)
/// matching `ResponseWindow.ShowInstance(UploadResult)`.
pub fn show(result: UploadResult, cx: &mut App) {
    cx.default_global::<OpenResponseWindow>();
    if let Some(handle) = cx.global::<OpenResponseWindow>().0 {
        let updated = handle.update(cx, |view, window, cx| {
            view.update_result(result.clone(), window, cx);
            window.activate_window();
        });
        if updated.is_ok() {
            return;
        }
    }
    // A request while the window is opening updates it with its result once it is open.
    let latest = result.clone();
    let Some(opening) = sharex_ui::single_window::begin_with("response window", cx, move |handle: &WindowHandle<ResponseWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| {
            view.update_result(latest, window, cx);
            window.activate_window();
        });
    }) else {
        return;
    };

    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(820.0), px(600.0)), cx);
    let title = SharedString::from(tr(u::ResponseWindow_ShareX_Response));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(title.clone()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_min_size: Some(gpui::size(px(620.0), px(440.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };

    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        window.on_window_should_close(cx, |_, cx| {
            cx.global_mut::<OpenResponseWindow>().0 = None;
            true
        });
        // Kept as the window opens, so that a second request finds it.
        cx.global_mut::<OpenResponseWindow>().0 = window.window_handle().downcast::<ResponseWindow>();
        cx.new(|cx| ResponseWindow::new(result, window, cx))
    });

    opening.detached(opened, "response window", cx);
}

/// Builds the formatted text shown in the Result tab (`ResponseWindow.BuildResultText`).
pub fn build_result_text(result: &UploadResult) -> String {
    let mut text = String::new();
    append_info(&mut text, tr(u::ResponseWindow_Shortened_URL), &result.shortened_url);
    append_info(&mut text, tr(u::ResponseWindow_URL), &result.url);
    append_info(&mut text, tr(u::ResponseWindow_Thumbnail_URL), &result.thumbnail_url);
    append_info(&mut text, tr(u::ResponseWindow_Deletion_URL), &result.deletion_url);
    if result.is_error() {
        append_info(&mut text, tr(u::Common_Error), &result.errors_text());
    }
    if text.is_empty() {
        tr(u::ResponseWindow_No_result_details_are_available).to_string()
    } else {
        text
    }
}

/// Builds the formatted text shown in the Response info tab (`ResponseWindow.BuildResponseInfoText`).
pub fn build_response_info_text(info: &ResponseInfo) -> String {
    let mut text = String::new();
    let status = format!("({}) {}", info.status, info.status_text);
    append_info(&mut text, tr(u::ResponseWindow_Status_code), &status);
    append_info(&mut text, tr(u::ResponseWindow_Response_URL), &info.url);
    if !info.headers.is_empty() {
        let headers = info
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        append_info(&mut text, tr(u::ResponseWindow_Headers), &headers);
    }
    append_info(&mut text, tr(u::ResponseWindow_Response_text), &info.text);
    text
}

/// Returns the raw response text displayed in the Response text tab.
pub fn raw_response_text(result: &UploadResult) -> &str {
    result
        .response_info
        .as_ref()
        .map(|i| i.text.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(result.response.as_str())
}

/// The texts of the three sections, in the order of [`Section::ALL`].
fn section_texts(result: &UploadResult) -> [String; 3] {
    let info = result.response_info.as_ref().map(build_response_info_text);
    [
        build_result_text(result),
        info.unwrap_or_else(|| tr(u::ResponseWindow_No_response_information_is_available).to_string()),
        raw_response_text(result).to_string(),
    ]
}

fn append_info(out: &mut String, name: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(name);
    out.push_str(":\n");
    out.push_str(value);
}

/// Lays a JSON text out (`Helpers.JSONFormat`) indented by 2 spaces, or with `pretty` off on one line. The numbers stay
/// as they are written: read as numbers, an id of 20 digits would lose its last ones. The strings are written without
/// the escapes they don't need (`\/`).
pub fn format_json(input: &str, pretty: bool) -> Result<String, String> {
    serde_json::from_str::<serde_json::Value>(input).map_err(|e| e.to_string())?;
    let line = |out: &mut String, depth: usize| {
        if pretty {
            out.push('\n');
            out.push_str(&"  ".repeat(depth));
        }
    };
    let mut out = String::with_capacity(input.len());
    let mut depth = 0;
    let mut chars = input.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        match c {
            '"' => {
                let mut end = input.len();
                while let Some((i, c)) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => {
                            end = i + 1;
                            break;
                        }
                        _ => {}
                    }
                }
                let string: String = serde_json::from_str(&input[start..end]).map_err(|e| e.to_string())?;
                out.push_str(&serde_json::to_string(&string).map_err(|e| e.to_string())?);
            }
            '{' | '[' => {
                out.push(c);
                while chars.next_if(|(_, c)| c.is_ascii_whitespace()).is_some() {}
                // An empty object or array stays on its line.
                if let Some((_, close)) = chars.next_if(|(_, c)| matches!(c, '}' | ']')) {
                    out.push(close);
                } else {
                    depth += 1;
                    line(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth -= 1;
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            c if c.is_ascii_whitespace() => {}
            c => out.push(c),
        }
    }
    Ok(out)
}

/// Pretty-formats an XML string with 2-space indentation (`Helpers.XMLFormat`),
/// validating well-formedness first.
pub fn format_xml(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("empty XML".into());
    }
    // Validate well-formedness and tokenize via a lightweight XML serializer.
    let bytes = trimmed.as_bytes();
    let mut tokens: Vec<XmlToken> = Vec::new();
    let mut i = 0;
    let mut depth: i32 = 0;
    let mut saw_element = false;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if trimmed[i..].starts_with("<!--") {
                let Some(end) = trimmed[i + 4..].find("-->") else {
                    return Err("unclosed XML comment".into());
                };
                let raw = trimmed[i..i + 4 + end + 3].to_string();
                tokens.push(XmlToken::Misc(raw));
                i += 4 + end + 3;
            } else if trimmed[i..].starts_with("<![CDATA[") {
                let Some(end) = trimmed[i + 9..].find("]]>") else {
                    return Err("unclosed CDATA section".into());
                };
                let raw = trimmed[i..i + 9 + end + 3].to_string();
                tokens.push(XmlToken::Text(raw));
                i += 9 + end + 3;
            } else if trimmed[i..].starts_with("<?") {
                let Some(end) = trimmed[i + 2..].find("?>") else {
                    return Err("unclosed XML processing instruction".into());
                };
                let raw = trimmed[i..i + 2 + end + 2].to_string();
                tokens.push(XmlToken::Misc(raw));
                i += 2 + end + 2;
            } else if trimmed[i..].starts_with("<!") {
                let Some(end) = find_tag_end(trimmed, i + 2) else {
                    return Err("unclosed XML declaration".into());
                };
                tokens.push(XmlToken::Misc(trimmed[i..=end].to_string()));
                i = end + 1;
            } else {
                let Some(end) = find_tag_end(trimmed, i + 1) else {
                    return Err("unclosed XML tag".into());
                };
                let tag = &trimmed[i..=end];
                if let Some(close_inner) = tag.strip_prefix("</").and_then(|s| s.strip_suffix('>')) {
                    let name = close_inner.trim();
                    if name.is_empty() {
                        return Err("empty closing XML tag".into());
                    }
                    depth -= 1;
                    if depth < 0 {
                        return Err("unexpected closing XML tag".into());
                    }
                    tokens.push(XmlToken::Close(name.to_string()));
                } else if tag.ends_with("/>") {
                    saw_element = true;
                    tokens.push(XmlToken::SelfClosing(tag.to_string()));
                } else {
                    let inner = &tag[1..tag.len() - 1];
                    let name = inner.split_whitespace().next().unwrap_or("");
                    if name.is_empty() {
                        return Err("empty opening XML tag".into());
                    }
                    saw_element = true;
                    depth += 1;
                    tokens.push(XmlToken::Open { name: name.to_string(), raw: tag.to_string() });
                }
                i = end + 1;
            }
        } else {
            let next = trimmed[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
            let text = trimmed[i..next].trim();
            if !text.is_empty() {
                tokens.push(XmlToken::Text(text.to_string()));
            }
            i = next;
        }
    }

    if !saw_element || depth != 0 {
        return Err("invalid or unbalanced XML document".into());
    }

    // Verify matching tag names with a stack.
    let mut stack: Vec<&str> = Vec::new();
    for tok in &tokens {
        match tok {
            XmlToken::Open { name, .. } => stack.push(name.as_str()),
            XmlToken::Close(name) => {
                if stack.pop() != Some(name.as_str()) {
                    return Err(format!("mismatched closing XML tag </{name}>"));
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("unclosed XML element".into());
    }

    let mut out = String::new();
    let mut indent = 0usize;
    let mut idx = 0usize;
    while idx < tokens.len() {
        match &tokens[idx] {
            XmlToken::Misc(raw) | XmlToken::SelfClosing(raw) => {
                push_indent(&mut out, indent);
                out.push_str(raw);
                out.push('\n');
                idx += 1;
            }
            XmlToken::Open { name, raw } => {
                // Keep `<tag>text</tag>` or `<tag></tag>` compact on one line like .NET `XDocument.ToString()`.
                if idx + 2 < tokens.len()
                    && let XmlToken::Text(t) = &tokens[idx + 1]
                    && let XmlToken::Close(close_name) = &tokens[idx + 2]
                    && close_name == name
                {
                    push_indent(&mut out, indent);
                    out.push_str(raw);
                    out.push_str(t);
                    out.push_str("</");
                    out.push_str(close_name);
                    out.push_str(">\n");
                    idx += 3;
                } else if idx + 1 < tokens.len()
                    && let XmlToken::Close(close_name) = &tokens[idx + 1]
                    && close_name == name
                {
                    push_indent(&mut out, indent);
                    out.push_str(raw);
                    out.push_str("</");
                    out.push_str(close_name);
                    out.push_str(">\n");
                    idx += 2;
                } else {
                    push_indent(&mut out, indent);
                    out.push_str(raw);
                    out.push('\n');
                    indent += 1;
                    idx += 1;
                }
            }
            XmlToken::Close(name) => {
                indent = indent.saturating_sub(1);
                push_indent(&mut out, indent);
                out.push_str("</");
                out.push_str(name);
                out.push_str(">\n");
                idx += 1;
            }
            XmlToken::Text(t) => {
                push_indent(&mut out, indent);
                out.push_str(t);
                out.push('\n');
                idx += 1;
            }
        }
    }
    Ok(out.trim_end_matches('\n').to_string())
}

enum XmlToken {
    Open { name: String, raw: String },
    Close(String),
    SelfClosing(String),
    Text(String),
    Misc(String),
}

fn find_tag_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

impl ResponseWindow {
    fn new(result: UploadResult, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let [result_text, response_info_text, response_text] =
            section_texts(&result).map(|text| cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(text))));

        Self {
            result,
            section: Section::Result,
            result_text,
            response_info_text,
            response_text,
            format_error: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
        }
    }

    fn update_result(&mut self, result: UploadResult, window: &mut Window, cx: &mut Context<Self>) {
        for (state, text) in [&self.result_text, &self.response_info_text, &self.response_text].into_iter().zip(section_texts(&result)) {
            state.set_text(text, window, cx);
        }
        self.result = result;
        self.format_error = None;
        cx.notify();
    }

    fn format_response(&mut self, json_mode: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.response_text.read(cx).value().to_string();
        if current.is_empty() {
            return;
        }
        let formatted = if json_mode { format_json(&current, true) } else { format_xml(&current) };
        match formatted {
            Ok(out) => {
                self.format_error = None;
                self.response_text.set_text(out, window, cx);
            }
            Err(_) => {
                self.format_error = Some(
                    tr(if json_mode {
                        u::ResponseWindow_JSON_formatting_failed
                    } else {
                        u::ResponseWindow_XML_formatting_failed
                    })
                    .to_string(),
                );
            }
        }
        cx.notify();
    }

    fn header(&self, p: &Palette, line_height: f32) -> gpui::Div {
        let summary = if self.result.is_error() {
            tr(u::ResponseWindow_The_upload_completed_with_an_error)
        } else {
            tr(u::ResponseWindow_Inspect_the_URLs_and_response_returned_by_the_destination)
        };
        div()
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .px(px(20.0))
            .py(px(18.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(
                div()
                    .w(px(44.0))
                    .h(px(44.0))
                    .flex_none()
                    .rounded(px(10.0))
                    .bg(accent_gradient(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(i::SERVER, 22.0, p.accent_foreground).on_accent(true)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        // Avalonia rounds each line up to whole pixels: 24px text takes 32, 13px text 18.
                        div()
                            .text_size(px(24.0))
                            .line_height(line_box(24.0, line_height))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text))
                            .child(SharedString::from(tr(u::ResponseWindow_Upload_response))),
                    )
                    .child(
                        // `TextBlock.page-description` keeps the global `TextBlock`'s SemiBold.
                        div()
                            .text_size(px(13.0))
                            .line_height(line_box(13.0, line_height))
                            .text_color(hsla(p.text_secondary))
                            .child(SharedString::from(summary)),
                    ),
            )
    }

    /// The section headers: a `ListBox` (`SectionList`), so one tab stop whose Left and Right keys switch sections.
    fn tabs(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let focus = sharex_ui::focus::list_focus("response-tabs", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let active = Some(self.section.index());
        let view = cx.entity().downgrade();
        let select = move |i: usize, _: &mut Window, cx: &mut gpui::App| {
            let _ = view.update(cx, |this, cx| {
                this.section = Section::ALL[i];
                cx.notify();
            });
        };
        let mut bar = sharex_ui::focus::list_keys(sharex_ui::a11y::list_box(div().id("response-tabs"), Section::ALL.len()), &focus, Section::ALL.len(), active, sharex_ui::focus::ListKind::Horizontal, select)
            .bg(hsla(p.background_toolbar))
            .rounded(px(6.0))
            .p(px(4.0))
            .flex()
            .items_center()
            .gap(px(3.0));
        for sec in Section::ALL {
            let selected = self.section == sec;
            let fg = if selected { p.accent_foreground } else { p.text };
            let hover = hsla(p.control_background_hover);
            let focus = focus.clone();
            bar = bar.child(
                sharex_ui::a11y::OptionA11y::new(sec.label(), sec.index(), selected, focus.is_focused(window) && selected)
                    .apply(div().id(SharedString::from(format!("response-tab-{}", sec.index())))).map(sharex_ui::focus::list_item)
                    .relative()
                    .px(px(11.0))
                    .py(px(6.0))
                    // The label's line is rounded up to 18, so the item is 30 high.
                    .line_height(line_box(13.0, Theme::get(cx).line_height))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(hsla(fg))
                    .when(selected, |d| d.bg(accent_gradient(p)))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(icon(sec.icon(), 15.0, sharex_ui::controls::list_item_icon_color(selected, p)).on_accent(selected))
                    .child(SharedString::from(sec.label()))
                    .when(ring && selected, |d| d.child(sharex_ui::combo::focus_ring(p)))
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &focus, sec.index(), active, move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.section = sec;
                                cx.notify();
                            });
                        })
                    }),
            );
        }
        div().flex().child(bar)
    }

    fn result_panel(&self, p: &Palette) -> AnyElement {
        let copy = |id: &'static str, label: sharex_l10n::Key, url: &str| {
            let url = url.to_string();
            (!url.is_empty()).then(|| action_button(id, i::COPY, tr(label), p).on_click(move |_, _, _| crate::tasks::log_copy_failure(crate::tasks::copy_text(&url))))
        };
        let result = &self.result;
        let open_url = result.url.clone();
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(copy("copy-shortened-url", u::ResponseWindow_Copy_shortened_URL, &result.shortened_url))
            .children(copy("copy-url", u::ResponseWindow_Copy_URL, &result.url))
            .when(!open_url.is_empty(), |d| {
                d.child(action_button("open-url", i::EXTERNAL_LINK, tr(u::ResponseWindow_Open_URL), p).on_click(move |_, _, _| sharex_core::shell::open_url(&open_url)))
            })
            .children(copy("copy-thumbnail-url", u::ResponseWindow_Copy_thumbnail_URL, &result.thumbnail_url))
            .children(copy("copy-deletion-url", u::ResponseWindow_Copy_deletion_URL, &result.deletion_url));

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(content_card(p).p(px(8.0)).child(bar))
            .child(editor_card(Section::Result, &self.result_text, true, p))
            .into_any_element()
    }

    fn response_info_panel(&self, p: &Palette) -> AnyElement {
        let info_entity = self.response_info_text.clone();
        let mut bar = div().flex().items_center().gap(px(6.0)).child(
            action_button("copy-response-info", i::COPY, tr(u::ResponseWindow_Copy_response_info), p).on_click(move |_, _, cx| {
                let text = info_entity.read(cx).value().to_string();
                if !text.is_empty() {
                    crate::tasks::log_copy_failure(crate::tasks::copy_text(&text));
                }
            }),
        );
        if let Some(resp_url) = self.result.response_info.as_ref().map(|r| r.url.clone()).filter(|u| !u.is_empty()) {
            bar = bar.child(action_button("open-response-url", i::EXTERNAL_LINK, tr(u::ResponseWindow_Open_response_URL), p).on_click(move |_, _, _| {
                sharex_core::shell::open_url(&resp_url);
            }));
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(content_card(p).p(px(8.0)).child(bar))
            .child(editor_card(Section::ResponseInfo, &self.response_info_text, true, p))
            .into_any_element()
    }

    fn response_text_panel(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let line_height = Theme::get(cx).line_height;
        let text_entity = self.response_text.clone();
        let bar = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                action_button("format-json", i::FILE_JSON, tr(u::ResponseWindow_JSON_format), p).on_click(cx.listener(|this, _, window, cx| {
                    this.format_response(true, window, cx);
                })),
            )
            .child(
                action_button("format-xml", i::CODE, tr(u::ResponseWindow_XML_format), p).on_click(cx.listener(|this, _, window, cx| {
                    this.format_response(false, window, cx);
                })),
            )
            .child(
                action_button("copy-response-text", i::COPY, tr(u::ResponseWindow_Copy_response), p).on_click(move |_, _, cx| {
                    let text = text_entity.read(cx).value().to_string();
                    if !text.is_empty() {
                        crate::tasks::log_copy_failure(crate::tasks::copy_text(&text));
                    }
                }),
            );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(content_card(p).p(px(8.0)).child(bar))
            // `FormatStatusText`'s row: hidden it is empty, but the grid's `RowSpacing` still puts 8 on each side of it,
            // so the text card sits 8 lower than on the other two pages (measured on the reference: 226 against 218).
            // Shown, it is a plain `TextBlock`: 13px SemiBold on an 18px line, wrapped.
            .child(div().when_some(self.format_error.clone(), |d, err| {
                d.line_height(line_box(13.0, line_height)).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(SharedString::from(err)))
            }))
            .child(editor_card(Section::ResponseText, &self.response_text, false, p))
            .into_any_element()
    }
}

fn content_card(p: &Palette) -> gpui::Div {
    crate::tool_style::panel_card(p)
}

/// Cascadia Mono's line spacing relative to its size: (ascender 1900 + descender 480) / 2048. A `TextBox` spaces its
/// lines by it without rounding (12px text: 13.95).
pub(crate) const CASCADIA_MONO_LINE_HEIGHT: f32 = 2380.0 / 2048.0;

/// A content card holding the `TextBox.response-text` of `section`: no border or background of its own, padding 11.
fn editor_card(section: Section, state: &Entity<TextareaState>, readonly: bool, p: &Palette) -> gpui::Div {
    content_card(p)
        .flex_1()
        .min_h_0()
        // The extra-small textarea pads its text 4 left and right and 0 above and below, so 7 more makes the 11.
        .px(px(7.0))
        .py(px(11.0))
        .text_font(sharex_ui::fonts::monospace())
        .text_size(px(12.0))
        .font_weight(FontWeight::NORMAL)
        .child(sharex_ui::text_menu::frame(true))
        .child(focused_response_text(state.clone(), p))
        .child(sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(state).appearance(false).aria_label(section.label()).readonly(readonly).with_size(gpui::component::Size::XSmall).text_size(px(12.0)).line_height(px(12.0 * CASCADIA_MONO_LINE_HEIGHT)).h_full(), state)))
}

/// The focused look of a `TextBox.response-text`, laid over the card inside its border and under the text. The class
/// sets `BorderThickness` 0 and a transparent background, but Fluent's and ShareX's `TextBox:focus` setters on
/// `PART_BorderElement` still apply: measured on the reference in dark and light, a focused box (read-only or not)
/// gets a 2px `ShareX.Brush.Border` border inside the card's own 1px one and the `Control.Background` fill, with the
/// `TextBox`'s corner radius of 4, and the text doesn't move.
fn focused_response_text(state: Entity<TextareaState>, p: &Palette) -> impl IntoElement {
    let look = sharex_ui::form::focused_text_box_look(true, true, p);
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let Some(look) = look.filter(|_| gpui::Focusable::focus_handle(&state, cx).is_focused(window)) else { return };
            window.paint_quad(gpui::quad(bounds, gpui::Corners::all(px(4.0)), hsla(look.background), gpui::Edges::all(px(sharex_ui::border::width_at(look.border_width, window.scale_factor()))), hsla(look.border), gpui::BorderStyle::Solid));
        },
    )
    .absolute()
    .inset_0()
}

fn action_button(id: &'static str, icon_key: &'static str, label: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    // Named after its text. `Button.compact` (`MinHeight` 30, `Padding` 10,4): the global `Button` style's
    // `Height="40"` still wins over the `MinHeight`, so it is 40 high.
    sharex_ui::a11y::name(button_frame(id, p, false, false), label)
        .h(px(40.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text))
        .child(sharex_ui::controls::button_icon(icon_key, 15.0, false, true, p))
        .child(SharedString::from(label))
}

impl Render for ResponseWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let header = self.header(&p, theme.line_height);
        let tabs = self.tabs(&p, window, cx);
        let body = match self.section {
            Section::Result => self.result_panel(&p),
            Section::ResponseInfo => self.response_info_panel(&p),
            Section::ResponseText => self.response_text_panel(&p, cx),
        };

        div()
            .id("response-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(tabs)
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_result_text_includes_present_fields_and_errors() {
        let empty = UploadResult::default();
        assert_eq!(build_result_text(&empty), tr(u::ResponseWindow_No_result_details_are_available));

        let res = UploadResult {
            url: "https://example.com/img.png".into(),
            thumbnail_url: "https://example.com/thumb.png".into(),
            shortened_url: "https://ex.co/1".into(),
            deletion_url: "https://example.com/del/1".into(),
            ..Default::default()
        };
        let text = build_result_text(&res);
        assert!(text.contains("https://ex.co/1"));
        assert!(text.contains("https://example.com/img.png"));
        assert!(text.contains("https://example.com/thumb.png"));
        assert!(text.contains("https://example.com/del/1"));
        // Shortened URL appears before URL (matching ResponseWindow.axaml.cs order)
        assert!(text.find("https://ex.co/1").unwrap() < text.find("https://example.com/img.png").unwrap());

        let err_res = UploadResult::error("boom");
        let err_text = build_result_text(&err_res);
        assert!(err_text.contains("boom"));
    }

    #[test]
    fn build_response_info_text_formats_status_url_headers_and_body() {
        let info = ResponseInfo {
            status: 201,
            status_text: "Created".into(),
            url: "https://api.example.com/upload".into(),
            headers: vec![("Content-Type".into(), "application/json".into()), ("X-Id".into(), "42".into())],
            text: r#"{"ok":true}"#.into(),
            bytes: Vec::new(),
        };
        let text = build_response_info_text(&info);
        assert!(text.contains("(201) Created"));
        assert!(text.contains("https://api.example.com/upload"));
        assert!(text.contains("Content-Type: application/json\nX-Id: 42"));
        assert!(text.contains(r#"{"ok":true}"#));
    }

    #[test]
    fn formatted_json_keeps_its_numbers() {
        let text = r#" { "id" : 12345678901234567890123, "price": 1.10, "e": 1E5, "a": [ ], "o": { },
            "s": "a \"b\", {c}: \\", "u": "https:\/\/x\/\u00e9", "l": [1, [2, null]] } "#;
        let short = r#"{"id":12345678901234567890123,"price":1.10,"e":1E5,"a":[],"o":{},"s":"a \"b\", {c}: \\","u":"https://x/é","l":[1,[2,null]]}"#;
        assert_eq!(format_json(text, false).unwrap(), short);
        let pretty = format_json(text, true).unwrap();
        assert!(pretty.starts_with("{\n  \"id\": 12345678901234567890123,\n  \"price\": 1.10,\n"), "{pretty}");
        assert!(pretty.ends_with("\"l\": [\n    1,\n    [\n      2,\n      null\n    ]\n  ]\n}"), "{pretty}");
        // The layout serde_json gives a text whose numbers it keeps.
        let plain = r#"{"a":[1,{"b":[]},{}],"c":"x","d":{"e":null}}"#;
        let value: serde_json::Value = serde_json::from_str(plain).unwrap();
        assert_eq!(format_json(plain, true).unwrap(), serde_json::to_string_pretty(&value).unwrap());
        assert_eq!(format_json(&format_json(plain, true).unwrap(), false).unwrap(), plain);
        assert_eq!(format_json(" 5 ", true).unwrap(), "5");
        assert!(format_json("[1,]", true).is_err());
    }

    #[test]
    fn json_and_xml_formatters_handle_valid_and_invalid_inputs() {
        let pretty_json = format_json(r#"{"a":1,"b":[true,"x"]}"#, true).unwrap();
        assert!(pretty_json.contains("\n  \"a\": 1,"));
        assert!(format_json("{bad json", true).is_err());

        let pretty_xml = format_xml(r#"<?xml version="1.0"?><root><item id="1">hello</item><empty/></root>"#).unwrap();
        assert_eq!(
            pretty_xml,
            "<?xml version=\"1.0\"?>\n<root>\n  <item id=\"1\">hello</item>\n  <empty/>\n</root>"
        );
        assert!(format_xml("<root><unclosed></root>").is_err());
        assert!(format_xml("plain text without tags").is_err());
    }
}
