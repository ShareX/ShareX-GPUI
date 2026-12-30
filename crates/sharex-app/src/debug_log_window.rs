//! The Debug log window (`ShareX/Presentation/DebugLog/DebugLogWindow.axaml`): the log of this run, updated as
//! lines are written, with Loaded assemblies, Copy all, Open log file and Upload log, and the startup path below.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::component::input::{RopeExt, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseUpEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, WindowHandle,
};
use sharex_core::debug_log;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::controls::{button_frame, button_icon};
use sharex_ui::{hsla, icon, Theme};
use std::path::PathBuf;

/// The single open window (`DebugLogWindowIntegration._window`).
#[derive(Default)]
struct OpenDebugLogWindow(Option<WindowHandle<DebugLogWindow>>);
impl Global for OpenDebugLogWindow {}

/// `DebugLogWindowIntegration.Show`: opens the window, or brings the open one to the front.
pub fn show(cx: &mut App) {
    cx.default_global::<OpenDebugLogWindow>();
    if let Some(handle) = cx.global::<OpenDebugLogWindow>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("debug log", cx) else { return };
    // 850x600, MinWidth 600, MinHeight 420, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(850.0), px(600.0)), cx);
    let title = SharedString::from(tr(m::DebugLogWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(600.0), px(420.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenDebugLogWindow>().0 = window.window_handle().downcast();
        cx.new(|cx| DebugLogWindow::new(window, cx))
    });
    opening.detached(opened, "debug log window", cx);
}

pub struct DebugLogWindow {
    log: Entity<TextareaState>,
    log_file: Option<PathBuf>,
    startup_path: PathBuf,
    confirm_upload: bool,
    subscription: u64,
    _updates: Task<()>,
    focus: FocusHandle,
}

impl DebugLogWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (sender, receiver) = async_channel::unbounded::<String>();
        let (text, log_file, subscription) = {
            let mut log = debug_log::get();
            // Only sends to a channel: the listener runs inside the logger and must not log.
            let (text, id) = log.subscribe(Box::new(move |line| {
                let _ = sender.try_send(line.to_string());
            }));
            (text, log.file_path().map(PathBuf::from), id)
        };
        let log = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(text)));
        // `CaretIndex = Text.Length`: start at the newest line.
        log.update(cx, |state, cx| {
            let end = state.text().offset_to_position(state.text().len());
            state.set_cursor_position(end, window, cx);
        });
        // `MessageAdded`, posted to the UI thread; lines written meanwhile are added together.
        let updates = cx.spawn_in(window, async move |this, cx| {
            while let Ok(mut lines) = receiver.recv().await {
                while let Ok(line) = receiver.try_recv() {
                    lines.push_str(&line);
                }
                if this.update_in(cx, |this, window, cx| this.append(&lines, window, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            log,
            log_file,
            startup_path: sharex_core::paths::application_folder(),
            confirm_upload: false,
            subscription,
            _updates: updates,
            focus: sharex_ui::focus::initial_focus(window, cx),
        }
    }

    /// `AppendMessage`: keeps a selection where it is, and follows the end only when the caret was there.
    fn append(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        if message.is_empty() {
            return;
        }
        self.log.update(cx, |state, cx| {
            let len = state.text().len();
            let selection = state.selected_range();
            let reversed = state.is_selection_reversed();
            let at_end = selection.is_empty() && selection.end >= len;
            state.set_selected_range(len..len, cx);
            state.insert(message.to_string(), window, cx);
            if at_end {
                let end = state.text().offset_to_position(state.text().len());
                state.set_cursor_position(end, window, cx);
            } else {
                state.set_selected_range_with_direction(selection, reversed, cx);
            }
        });
    }

    fn text(&self, cx: &App) -> String {
        self.log.read(cx).value().to_string()
    }

    /// `OnLoadedAssembliesClick`. ShareX's crates are built into the executable, so it is the one module loaded
    /// from the startup folder.
    fn log_loaded_assemblies(&mut self) {
        let name = std::env::current_exe().map(sharex_core::files::file_name).unwrap_or_default();
        log::info!("Loaded assemblies:\n{name}");
    }

    /// `OnLogDoubleTapped`: a double click on a web address opens it.
    fn on_log_mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.button != MouseButton::Left || e.click_count != 2 {
            return;
        }
        let state = self.log.read(cx);
        let text = state.value();
        if let Some(url) = url_at(&text, state.selected_range().start) {
            sharex_core::shell::open_url(url);
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A scroll bar's open menu closes on Escape itself.
        if e.keystroke.key != "escape" || sharex_ui::flyout::has_focus(window) {
            return;
        }
        if self.confirm_upload {
            self.confirm_upload = false;
            cx.notify();
        } else {
            window.remove_window();
        }
        cx.stop_propagation();
    }

    fn upload(&mut self, cx: &mut Context<Self>) {
        self.confirm_upload = false;
        cx.notify();
        let text = self.text(cx);
        if !text.is_empty() {
            let task = AppState::get(cx).default_task_settings();
            cx.defer(move |cx| crate::upload_jobs::upload_text(text, task, false, cx));
        }
    }

    /// `Border.tool-panel.docked-top-toolbar`: padding 8, border 1,0,1,1, radius 0,0,4,4; column spacing 6, Upload
    /// log on the right.
    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .docked_top_toolbar(p)
            .flex()
            // Onto a second row in a narrow window, where most languages' texts don't fit beside each other.
            .flex_wrap()
            .gap(px(6.0))
            .child(compact_button("loaded-assemblies", i::BLOCKS, tr(m::DebugLogWindow_LoadedAssemblies), true, p).on_click(cx.listener(|this, _, _, _| this.log_loaded_assemblies())))
            .child(compact_button("copy-all", i::COPY, tr(m::DebugLogWindow_CopyAll), true, p).on_click(cx.listener(|this, _, _, cx| {
                let text = this.text(cx);
                let text = text.trim();
                if !text.is_empty()
                    && let Err(e) = crate::tasks::copy_text(text)
                {
                    log::warn!("copying the debug log failed: {e:#}");
                }
            })))
            .child(compact_button("open-log-file", i::FILE_TEXT, tr(m::DebugLogWindow_OpenLogFile), self.log_file.is_some(), p).when_some(self.log_file.clone(), |d, path| {
                d.on_click(move |_, _, _| sharex_core::shell::open_path(&path))
            }))
            .child(compact_button("upload-log", i::UPLOAD, tr(m::DebugLogWindow_UploadLog), true, p).ml_auto().on_click(cx.listener(|this, _, _, cx| {
                if !this.text(cx).is_empty() {
                    this.confirm_upload = true;
                    cx.notify();
                }
            })))
    }

    /// `UploadConfirmationOverlay`: a 440 wide `tool-panel` (padding 18) on the `Overlay.Modal` scrim, which does
    /// nothing when clicked.
    fn upload_confirmation(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let panel = div()
            .w(px(440.0))
            .p(px(18.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(i::WARNING, 20.0, p.task_cancel_border))
                    // `TextBlock.section-heading`.
                    .child(div().flex_1().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(m::DebugLogWindow_UploadPrompt))),
            )
            .child(div().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(m::MainForm_UploadDebugLogWarning))))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(sharex_ui::a11y::name(sharex_ui::dialog::button("cancel-upload", p), tr(m::DebugLogWindow_Cancel)).child(tr(m::DebugLogWindow_Cancel)).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_upload = false;
                        cx.notify();
                    })))
                    .child(sharex_ui::a11y::name(sharex_ui::dialog::button("confirm-upload", p), tr(m::DebugLogWindow_Upload)).child(tr(m::DebugLogWindow_Upload)).on_click(cx.listener(|this, _, _, cx| this.upload(cx)))),
            );
        sharex_ui::dialog::modal(panel, p, |_, _| {}).into_any_element()
    }
}

impl Drop for DebugLogWindow {
    fn drop(&mut self) {
        debug_log::get().unsubscribe(self.subscription);
    }
}

/// `Button.compact` (height 34, padding 10,4) with an icon and its label 7 apart; the icon takes the button's 13px
/// font size.
pub(crate) fn compact_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .h(px(sharex_ui::layout_round::round_up(34.0, sharex_ui::border::scale())))
        .px(px(10.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest))
        .when(enabled, |d| d.cursor_pointer())
        .child(sharex_ui::fields::icon_label(7.0, |size| button_icon(icon_key, size, false, enabled, p), sharex_ui::rounded_text::rounded_text(label)))
}

/// `AppDomain.BaseDirectory` as ShareX shows it: with a separator at the end.
fn display_folder(path: &std::path::Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if !text.ends_with(std::path::MAIN_SEPARATOR) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

/// `GetUrlAtCaret`: the word around `offset` (between white space, without quotes, brackets, commas and semicolons
/// around it) when it is an absolute http or https address.
pub fn url_at(text: &str, offset: usize) -> Option<&str> {
    let mut index = offset.min(text.len());
    if index == text.len() {
        index = text.char_indices().next_back()?.0;
    }
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    let start = text[..index].rfind(char::is_whitespace).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let end = text[index..].find(char::is_whitespace).map_or(text.len(), |i| index + i);
    let candidate = text[start..end].trim_matches(['"', '\'', '(', ')', '[', ']', '{', '}', ',', ';']);
    let lower = candidate.to_ascii_lowercase();
    let rest = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty()).then_some(candidate)
}

impl Render for DebugLogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let startup_path = self.startup_path.clone();
        div()
            .id("debug-log-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .capture_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(
                // Margin 12,0,12,12; rows 8 apart.
                div()
                    .size_full()
                    .px(px(12.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.toolbar(&p, cx))
                    .child(
                        // `Border.tool-panel` (padding 1) around the read-only `TextBox` (padding 9, no border).
                        div()
                            .id("debug-log-text")
                            .flex_1()
                            .min_h_0()
                            .p(px(1.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_log_mouse_up))
                            .child(
                                // The extra-small textarea pads its text 4 left and right, so 5 more makes ShareX's 9.
                                div()
                                    .size_full()
                                    .px(px(5.0))
                                    .py(px(9.0))
                                    .bg(hsla(p.control_background))
                                    .rounded(px(3.0))
                                    // `Cascadia Mono, Consolas, monospace`: the system's monospace font where Cascadia
                                    // Mono isn't installed (Linux, macOS), not the UI font.
                                    .text_font(sharex_ui::fonts::monospace())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text))
                                    .child(sharex_ui::text_menu::frame(true))
                                    .child(
                                        // Cascadia Mono 12 lines are 14 apart in ShareX.
                                        sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&self.log)
                                            .aria_label(tr(m::DebugLogWindow_Title))
                                            .appearance(false)
                                            .readonly(true)
                                            .with_size(gpui::component::Size::XSmall)
                                            .text_size(px(12.0))
                                            .line_height(px(14.0))
                                            .h_full(), &self.log)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(div().font_weight(FontWeight::NORMAL).child(tr(m::DebugLogWindow_StartupPath)))
                            .child(
                                // `HyperlinkButton`, padding 0: Fluent's 14px normal text, underlined.
                                // A `Button` named after the folder for screen readers (`HyperlinkButton` is a `Button`).
                                sharex_ui::a11y::button(div().id("startup-path"), display_folder(&startup_path))
                                    .min_w_0()
                                    .truncate()
                                    .cursor_pointer()
                                    .text_size(px(14.0))
                                    // Avalonia rounds the 18.6px line of 14px Segoe UI to 19.
                                    .line_height(px(19.0))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.link))
                                    .underline()
                                    .child(SharedString::from(display_folder(&startup_path)))
                                    .on_click(move |_, _, _| sharex_core::shell::open_path(&startup_path))
                                    .map(|d| sharex_ui::focus::tab_stop(d, true, &p)),
                            ),
                    ),
            )
            .when(self.confirm_upload, |d| d.child(self.upload_confirmation(&p, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::url_at;

    #[test]
    fn finds_the_web_address_around_the_caret() {
        let text = "2026-11-23 09:05:07.042 - URL: https://example.com/a?b=1 done";
        let inside = text.find("example").unwrap();
        assert_eq!(url_at(text, inside), Some("https://example.com/a?b=1"));
        assert_eq!(url_at(text, text.find("done").unwrap()), None);
        assert_eq!(url_at("(\"http://x.org/\"),", 5), Some("http://x.org/"));
        assert_eq!(url_at("see https://example.com", 100), Some("https://example.com"));
        assert_eq!(url_at("ftp://example.com", 3), None);
        assert_eq!(url_at("https://", 3), None);
        assert_eq!(url_at("", 0), None);
        assert_eq!(url_at("é https://ü.example", 1), None);
    }
}
