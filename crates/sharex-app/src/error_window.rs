//! The Error window (`ShareX.HelpersLib/Presentation/Error/ErrorWindow.axaml` and `ErrorWindowIntegration`): a
//! heading, the error's title in a card, the error text in a read-only monospaced text box, and Send bug report,
//! Open log file and OK (or Continue and Quit after an unhandled exception) below.
//!
//! Like `ErrorWindowIntegration.Show`, each call opens a new window (`window.Show()`, not a dialog): 760x560,
//! min 620x440, `Topmost`, centred on the screen, with the text box focused and its caret at the end. Enter presses
//! the default button (`IsDefault`) unless a button has the focus; Escape does nothing, as in the reference.
//!
//! The reference blocks its caller in a nested dispatcher frame until the window closes; nothing the Rust callers do
//! waits for that, so the window just opens.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tasks::TaskItem;
use gpui::component::input::{InputEvent, RopeExt, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, Focusable, prelude::FluentBuilder, px, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window,
};
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr};
use sharex_theme::Palette;
use sharex_ui::{content_text, dialog, hsla, Theme};
use std::path::{Path, PathBuf};

/// `Links.GitHubIssues`.
pub const GITHUB_ISSUES: &str = "https://github.com/ShareX/ShareX/issues?q=is%3Aissue";

/// What the window shows: `ErrorWindow`'s constructor arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorReport {
    /// `errorTitle`, shown in the card above the text.
    pub title: String,
    /// `errorMessage`, shown in the text box.
    pub message: String,
    /// `logFilePath`: Open log file opens it, and is shown only while the file exists.
    pub log_file: Option<PathBuf>,
    /// `bugReportPath`: Send bug report opens it, and is shown only when it is set.
    pub bug_report_url: Option<String>,
    /// `unhandledException`: Continue and Quit instead of OK.
    pub unhandled_exception: bool,
}

/// The buttons the window shows (`ErrorWindow`'s `IsVisible` settings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons {
    pub bug_report: bool,
    pub open_log: bool,
    pub continue_quit: bool,
    pub ok: bool,
}

impl Buttons {
    /// The buttons for `report`; `exists` checks a file on disk (`File.Exists`), when the window opens.
    pub fn of(report: &ErrorReport, exists: impl Fn(&Path) -> bool) -> Self {
        Buttons {
            bug_report: report.bug_report_url.as_deref().is_some_and(|u| !u.is_empty()),
            open_log: report.log_file.as_deref().is_some_and(|p| !p.as_os_str().is_empty() && exists(p)),
            continue_quit: report.unhandled_exception,
            ok: !report.unhandled_exception,
        }
    }
}

/// The text `WorkerTask.ShowErrorWindow` shows for a task (`Info.Result.ErrorsToString()`): its upload errors, one
/// after another with a blank line between them, when the result is an error. A task that failed before it uploaded
/// has no result, only its own error (the menu's `Status::error` reads it the same way). `None` when there is
/// nothing to show, as the reference opens no window for empty errors.
pub fn task_errors(task: &TaskItem) -> Option<String> {
    let text = match &task.upload_result {
        Some(result) if result.is_error() => result.errors_text(),
        Some(_) => return None,
        None => task.error.clone()?,
    };
    (!text.is_empty()).then_some(text)
}

/// `WorkerTask.ShowErrorWindow`: the task's errors titled "Upload errors", with the log file and the GitHub issues
/// page, and OK.
pub fn show_task_errors(task: &TaskItem, cx: &mut App) {
    let Some(message) = task_errors(task) else { return };
    let log_file = crate::state::AppState::get(cx).paths.log_file();
    show(
        ErrorReport {
            title: tr(m::UploadInfoManager_ShowErrors_Upload_errors).to_string(),
            message,
            log_file,
            bug_report_url: Some(GITHUB_ISSUES.to_string()),
            unhandled_exception: false,
        },
        cx,
    );
}

/// The crash report (`sharex --crash-report`): the Error window, in a process of its own that a crashed ShareX started,
/// with the crash's details, the log file and the GitHub issues page, and OK. The process ends with the window, or at
/// once when it can't open.
pub fn show_crash(details: String, log_file: Option<PathBuf>, cx: &mut App) {
    let report = ErrorReport {
        title: tr(h::ErrorWindow_Crashed).to_string(),
        message: details,
        log_file,
        bug_report_url: Some(GITHUB_ISSUES.to_string()),
        unhandled_exception: false,
    };
    // The caret at the start: the crash's message and where it happened come first, the backtrace after.
    sharex_ui::when_open(open(report, Caret::Start, cx), cx, |opened, cx| {
        if let Err(e) = opened {
            log::error!("opening the crash report failed: {e:#}");
            cx.quit();
        }
    });
}

/// `ErrorWindowIntegration.Show`: opens a new Error window for `report`.
pub fn show(report: ErrorReport, cx: &mut App) {
    let opened = open(report, Caret::End, cx);
    sharex_ui::open_detached(opened, "error window", cx);
}

/// Where the text box's caret starts, which scrolls the text there.
#[derive(Clone, Copy)]
enum Caret {
    Start,
    End,
}

fn open(report: ErrorReport, caret: Caret, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::WindowHandle<ErrorWindow>>> {
    if report.unhandled_exception {
        // `DebugHelper.WriteException(errorMessage, "Unhandled exception")`.
        log::error!("Unhandled exception:\n{}", report.message);
    }
    // Width 760, Height 560, MinWidth 620, MinHeight 440, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(760.0), px(560.0)), cx);
    let title = SharedString::from(tr(h::ErrorWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(620.0), px(440.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `Topmost="True"`.
        crate::platform::set_topmost(window, true);
        cx.new(|cx| ErrorWindow::new(report, caret, window, cx))
    })
}

pub struct ErrorWindow {
    report: ErrorReport,
    buttons: Buttons,
    text: Entity<TextareaState>,
    focus: FocusHandle,
    _enter: Subscription,
}

impl ErrorWindow {
    fn new(report: ErrorReport, caret: Caret, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let buttons = Buttons::of(&report, Path::is_file);
        // `AcceptsReturn` but read-only: a plain Enter goes on to the default button, as Avalonia's `IsDefault` does.
        let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).submit_on_enter(true).default_value(report.message.clone())));
        let enter = cx.subscribe_in(&text, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { secondary: false, shift: false } => this.press_default(window, cx),
            // The 2px border of the focused text box.
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
            _ => {}
        });
        let focus = sharex_ui::focus::initial_focus(window, cx);
        // `OnOpened`: `ExceptionTextBox.Focus()` and `CaretIndex = Text.Length` (or 0 for a crash report).
        text.update(cx, |state, cx| {
            let offset = match caret {
                Caret::Start => 0,
                Caret::End => state.text().len(),
            };
            let position = state.text().offset_to_position(offset);
            state.set_cursor_position(position, window, cx);
            state.focus(window, cx);
        });
        Self { report, buttons, text, focus, _enter: enter }
    }

    /// The `IsDefault` button: OK, or Continue after an unhandled exception. Both close the window.
    fn press_default(&mut self, window: &mut Window, _: &mut Context<Self>) {
        if self.buttons.continue_quit {
            log::info!("ShareX continue.");
        }
        window.remove_window();
    }

    /// Enter with the focus outside the text box and the buttons (a focused button clicks itself and keeps the key).
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
            self.press_default(window, cx);
            cx.stop_propagation();
        }
    }

    /// The toolbar band (`Background.Toolbar`, padding 18,12): the 40px warning tile, the heading and the description.
    fn header(&self, p: &Palette) -> gpui::Div {
        div()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                crate::tool_style::header_icon_tile(i::WARNING, p),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    // Avalonia rounds each line up to whole pixels: 19px text takes 26, 13px text 18.
                    .child(div().text_size(px(19.0)).line_height(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.accent_text)).child(tr(h::ErrorWindow_Heading)))
                    .child(div().line_height(px(18.0)).text_color(hsla(p.text_secondary)).child(tr(h::ErrorWindow_Description))),
            )
    }

    /// `ExceptionTextBox`: a `TextBox` (border 1, radius 4, padding 9,7) in Cascadia Mono 12, not wrapped, scrolling
    /// both ways. Focused, its border is 2px (Fluent's `TextControlBorderThemeThicknessFocused`, which the ShareX
    /// `:focus` style keeps) without moving the text: a second 1px border just inside the first.
    fn text_box(&self, p: &Palette, window: &Window, cx: &App) -> gpui::Div {
        let hover = hsla(p.control_background_hover);
        let focused = self.text.read(cx).focus_handle(cx).is_focused(window);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover))
            // The extra-small textarea pads its text 4 left and right, so 5 more makes the 9.
            .px(px(5.0))
            .py(px(7.0))
            .text_font("Cascadia Mono")
            .text_size(px(12.0))
            .text_color(hsla(p.text))
            .child(sharex_ui::text_menu::frame(true))
            .child(
                // Cascadia Mono 12 lines are 14 apart in ShareX. Named after the error's title in the card above it
                // (D034).
                sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&self.text).appearance(false).aria_label(self.report.title.clone()).readonly(true).with_size(gpui::component::Size::XSmall).text_size(px(12.0)).line_height(px(14.0)).h_full(), &self.text)),
            )
            .when(focused, |d| d.child(div().absolute().inset_0().rounded(px(3.0)).scaled_border(1.0).border_color(hsla(p.border))))
    }

    /// The buttons row (column spacing 7): Send bug report and Open log file on the left, the others on the right.
    fn button_row(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let b = self.buttons;
        let bug_report = self.report.bug_report_url.clone().unwrap_or_default();
        let log_file = self.report.log_file.clone().unwrap_or_default();
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .when(b.bug_report, |d| {
                d.child(compact(sharex_ui::a11y::name(dialog::button("send-bug-report", p), tr(h::ErrorWindow_Send_bug_report))).child(tr(h::ErrorWindow_Send_bug_report)).on_click(move |_, _, _| sharex_core::shell::open_url(&bug_report)))
            })
            .when(b.open_log, |d| d.child(compact(sharex_ui::a11y::name(dialog::button("open-log-file", p), tr(h::ErrorWindow_Open_log_file))).child(tr(h::ErrorWindow_Open_log_file)).on_click(move |_, _, _| sharex_core::shell::open_path(&log_file))))
            .child(div().flex_1())
            .when(b.continue_quit, |d| {
                d.child(compact(sharex_ui::a11y::name(dialog::primary_button("continue", p), tr(h::ErrorWindow_Continue))).child(tr(h::ErrorWindow_Continue)).on_click(cx.listener(|this, _, window, cx| this.press_default(window, cx))))
                    .child(compact(sharex_ui::a11y::name(dialog::button("quit", p), tr(h::ErrorWindow_Quit))).child(tr(h::ErrorWindow_Quit)).on_click(|_, window, cx| {
                        log::info!("ShareX closing. Reason: Unhandled exception.");
                        window.remove_window();
                        crate::exit(cx);
                    }))
            })
            .when(b.ok, |d| d.child(compact(sharex_ui::a11y::name(dialog::primary_button("ok", p), tr(h::ErrorWindow_OK))).child(tr(h::ErrorWindow_OK)).on_click(cx.listener(|this, _, window, cx| this.press_default(window, cx)))))
    }
}

/// `Button.compact`: height 36, min width 104, padding 12,5.
fn compact(button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.h(px(36.0)).min_h(px(36.0)).min_w(px(104.0)).px(px(12.0)).py(px(5.0)).cursor_pointer()
}

impl Render for ErrorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        div()
            .id("error-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(self.header(&p))
            .child(
                // Margin 18,14,18,18; rows 10 apart.
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(18.0))
                    .pt(px(14.0))
                    .pb(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        // `Border.panel-card` (padding 11,9) with `ErrorTitleText` (14, wrapped).
                        div()
                            .px(px(11.0))
                            .py(px(9.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(6.0))
                            .text_size(px(14.0))
                            .child(sharex_ui::line_text::wrapping(SharedString::from(self.report.title.clone()))),
                    )
                    .child(self.text_box(&p, window, cx))
                    .child(content_text(self.button_row(&p, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_uploaders::UploadResult;

    fn task() -> TaskItem {
        TaskItem::new(1, "a.png".into(), None, sharex_uploaders::DataKind::Image, sharex_core::TaskStatus::Failed, None)
    }

    #[test]
    fn several_upload_errors_are_shown_with_a_blank_line_between() {
        let mut t = task();
        t.upload_result = Some(UploadResult { errors: vec!["Upload failed: Internal error".into(), "Error message:\nboom\n".into()], ..Default::default() });
        assert_eq!(task_errors(&t).as_deref(), Some("Upload failed: Internal error\n\nError message:\nboom\n"));
        t.upload_result = Some(UploadResult::error("one"));
        assert_eq!(task_errors(&t).as_deref(), Some("one"));
    }

    #[test]
    fn only_a_result_that_is_an_error_shows_errors() {
        let mut t = task();
        // Errors with the URL there (a shortener that failed after the upload) are not an error (`IsError`).
        t.upload_result = Some(UploadResult { url: "https://u".into(), errors: vec!["shortener".into()], ..Default::default() });
        t.error = Some("ignored".into());
        assert_eq!(task_errors(&t), None);
        t.upload_result = Some(UploadResult { errors: vec![String::new()], ..Default::default() });
        assert_eq!(task_errors(&t), None, "no window for empty errors");
        t.upload_result = None;
        assert_eq!(task_errors(&t).as_deref(), Some("ignored"), "a task that failed before uploading shows its own error");
        t.error = None;
        assert_eq!(task_errors(&t), None);
    }

    #[test]
    fn the_buttons_follow_the_report() {
        let report = ErrorReport {
            title: "Upload errors".into(),
            message: "x".into(),
            log_file: Some(PathBuf::from("log.txt")),
            bug_report_url: Some(GITHUB_ISSUES.into()),
            unhandled_exception: false,
        };
        assert_eq!(Buttons::of(&report, |_| true), Buttons { bug_report: true, open_log: true, continue_quit: false, ok: true });
        // Open log file only while the file exists.
        assert_eq!(Buttons::of(&report, |_| false), Buttons { bug_report: true, open_log: false, continue_quit: false, ok: true });
        let unhandled = ErrorReport { log_file: None, bug_report_url: Some(String::new()), unhandled_exception: true, ..report };
        assert_eq!(Buttons::of(&unhandled, |_| true), Buttons { bug_report: false, open_log: false, continue_quit: true, ok: false });
    }
}
