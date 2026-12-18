//! The two upload confirmations (`ShareX/Presentation/UploadConfirmation`): the Upload files window
//! (`MultiUploadConfirmationWindow`), which `UploadManager.IsUploadConfirmed` opens before more than 10 files are
//! uploaded while `ShowMultiUploadWarning` is on, and the Large file upload window (`LargeFileUploadWarningWindow`),
//! which `WorkerTask.DoUploadJob` opens before a task uploads more than `ShowLargeFileSizeWarning` MB.
//!
//! Both are the same window: 440 wide, sized to their content, not resizable, on top, off the taskbar, centred on the
//! screen and activated. A card holds the 32px icon (files in the accent colour, or a warning in the cancel colour),
//! the 15px message and the "Don't show this message again." check box; below it, on the right, the primary button
//! (Upload or Continue, Enter) and Cancel (Escape). Closing the window with its close button answers Cancel. Each
//! caller waits for the answer without blocking the app: the reference pushes a dispatcher frame or blocks the task's
//! worker thread, here the caller awaits [`ask`].

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::{
    div, prelude::FluentBuilder, px, App, AppContext, Context, FocusHandle, FontWeight, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, WindowBounds,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::controls::ButtonContent;
use sharex_ui::size_to_content::{fit_window, measure, Fit, Placement};
use sharex_ui::{hsla, icon, Theme};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// Which confirmation to ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `MultiUploadConfirmationWindow(fileCount)`.
    MultiUpload(usize),
    /// `LargeFileUploadWarningWindow`.
    LargeFile,
}

/// How the window closed (`MultiUploadConfirmationResult`, `LargeFileUploadWarningResult`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// Upload or Continue was clicked (`IsConfirmed`, `ShouldContinue`).
    pub confirmed: bool,
    /// "Don't show this message again." was checked, whichever button closed the window.
    pub dont_show_again: bool,
}

/// The texts of a window.
struct Texts {
    title: String,
    message: String,
    dont_show_again: &'static str,
    confirm: &'static str,
    cancel: &'static str,
}

impl Kind {
    fn texts(self) -> Texts {
        match self {
            Kind::MultiUpload(count) => Texts {
                title: tr(m::MultiUploadConfirmationWindow_Title).to_string(),
                message: tr(m::MultiUploadConfirmationWindow_Message).replace("{0}", &count.to_string()),
                dont_show_again: tr(m::MultiUploadConfirmationWindow_DontShowAgain),
                confirm: tr(m::MultiUploadConfirmationWindow_Upload),
                cancel: tr(m::MultiUploadConfirmationWindow_Cancel),
            },
            Kind::LargeFile => Texts {
                title: tr(m::LargeFileUploadWarningWindow_Title).to_string(),
                message: tr(m::LargeFileUploadWarningWindow_Message).to_string(),
                dont_show_again: tr(m::LargeFileUploadWarningWindow_DontShowAgain),
                confirm: tr(m::LargeFileUploadWarningWindow_Continue),
                cancel: tr(m::LargeFileUploadWarningWindow_Cancel),
            },
        }
    }
}

/// `ShowLargeFileSizeWarning` in bytes: megabytes of 1024 × 1024 with `BinaryUnits`, else of 1000 × 1000; `None`
/// when the warning is off (0 or less).
pub fn large_file_limit(megabytes: i32, binary_units: bool) -> Option<u64> {
    let mb = u64::try_from(megabytes).ok().filter(|mb| *mb > 0)?;
    Some(if binary_units { mb * 1024 * 1024 } else { mb * 1000 * 1000 })
}

/// Whether more than 10 files need the Upload files window first (`files.Length <= 10 || IsUploadConfirmed`).
pub fn needs_multi_upload_confirmation(count: usize, show_multi_upload_warning: bool) -> bool {
    count > 10 && show_multi_upload_warning
}

/// Pure FIFO queue ensuring at most one confirmation window opens at a time.
struct FifoQueue<T> {
    active: bool,
    pending: VecDeque<T>,
}

impl<T> Default for FifoQueue<T> {
    fn default() -> Self {
        Self { active: false, pending: VecDeque::new() }
    }
}

impl<T> FifoQueue<T> {
    fn enqueue(&mut self, item: T) -> Option<T> {
        if !self.active {
            self.active = true;
            Some(item)
        } else {
            self.pending.push_back(item);
            None
        }
    }

    fn finish_current(&mut self) -> Option<T> {
        if let Some(next) = self.pending.pop_front() {
            self.active = true;
            Some(next)
        } else {
            self.active = false;
            None
        }
    }
}

struct PendingPrompt {
    kind: Kind,
    reply: async_channel::Sender<Answer>,
}

#[derive(Default)]
struct ConfirmationQueueGlobal(FifoQueue<PendingPrompt>);

impl Global for ConfirmationQueueGlobal {}

fn finish_queued_prompt(cx: &mut App) {
    if !cx.has_global::<ConfirmationQueueGlobal>() {
        return;
    }
    let next = cx.global_mut::<ConfirmationQueueGlobal>().0.finish_current();
    if let Some(prompt) = next {
        cx.defer(move |cx| open_prompt(prompt, cx));
    }
}

fn open_prompt(prompt: PendingPrompt, cx: &mut App) {
    let PendingPrompt { kind, reply } = prompt;
    let texts = kind.texts();
    // `Width="440"`, `SizeToContent="Height"`, `CanResize="False"`, `CenterScreen`, no owner; the height follows the
    // content.
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(440.0), px(170.0)), cx);
    let title = SharedString::from(texts.title);
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let for_window = reply.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `ShowInTaskbar="False"` (Windows and X11; on Windows a window without an owner needs a hidden one), `Topmost="True"`, and
        // `Activate()` when it opens.
        if let Some(hidden) = sharex_ui::native::hidden_owner() {
            sharex_ui::native::set_owner(window, hidden);
        }
        sharex_ui::native::hide_from_taskbar(window);
        crate::platform::set_topmost(window, true);
        window.activate_window();
        let view = cx.new(|cx| UploadConfirmationWindow::new(kind, for_window, window, cx));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |v, cx| v.reply(false, cx));
            true
        });
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| {
        if let Err(e) = opened {
            log::error!("opening the upload confirmation window failed: {e:#}");
            let _ = reply.try_send(Answer::default());
            finish_queued_prompt(cx);
        }
    });
}

/// Opens the window (`…WindowIntegration.Show`: `window.Show()`, no owner, `CenterScreen`, whichever window the upload
/// came from). The receiver gets the answer once the window closes, however it closes; a window that can't open
/// answers Cancel. Concurrent requests are serialized FIFO.
pub fn ask(kind: Kind, cx: &mut App) -> async_channel::Receiver<Answer> {
    let (reply, answer) = async_channel::bounded(1);
    if !cx.has_global::<ConfirmationQueueGlobal>() {
        cx.set_global(ConfirmationQueueGlobal::default());
    }
    let next = cx.global_mut::<ConfirmationQueueGlobal>().0.enqueue(PendingPrompt { kind, reply });
    if let Some(prompt) = next {
        cx.defer(move |cx| open_prompt(prompt, cx));
    }
    answer
}

pub struct UploadConfirmationWindow {
    kind: Kind,
    texts: Texts,
    dont_show_again: bool,
    /// Until the window is answered.
    reply: Option<async_channel::Sender<Answer>>,
    focus: FocusHandle,
    fit: Rc<RefCell<Fit>>,
    height: Rc<Cell<f32>>,
}

impl UploadConfirmationWindow {
    fn new(kind: Kind, reply: async_channel::Sender<Answer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Gone without an answer (ShareX quits): Cancel.
        cx.on_release(|v: &mut Self, cx| v.reply(false, cx)).detach();
        let focus = sharex_ui::focus::initial_focus(window, cx);
        Self { kind, texts: kind.texts(), dont_show_again: false, reply: Some(reply), focus, fit: Rc::default(), height: Rc::default() }
    }

    /// Hands the answer to the caller that waits, once, and advances any queued confirmation prompt.
    fn reply(&mut self, confirmed: bool, cx: &mut App) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(Answer { confirmed, dont_show_again: self.dont_show_again });
            finish_queued_prompt(cx);
        }
    }

    fn close(&mut self, confirmed: bool, window: &mut Window, cx: &mut App) {
        self.reply(confirmed, cx);
        window.remove_window();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            // `IsDefault="True"` on the primary button, `IsCancel="True"` on Cancel.
            "enter" => {
                self.close(true, window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                self.close(false, window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

/// A `Button.compact` (`MinWidth="96"`, padding 14,5). Its `MinHeight="32"` loses to ShareX's own button height of 40,
/// as measured on the reference.
fn compact(id: &'static str, label: &'static str, primary: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    let content = if primary { ButtonContent::Primary } else { ButtonContent::Text };
    sharex_ui::a11y::name(sharex_ui::dialog::button_for(id, content, true, p), label)
        .min_w(px(96.0))
        .px(px(14.0))
        .py(px(5.0))
        .child(label)
}

impl Render for UploadConfirmationWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let lh = theme.line_height;
        // `AppIcons.Files` in `Accent.Icon`, or `AppIcons.Warning` in `TaskMode.Cancel.Border`.
        let (glyph, color) = match self.kind {
            Kind::MultiUpload(_) => (i::FILES, p.accent_icon),
            Kind::LargeFile => (i::WARNING, p.task_cancel_border),
        };
        let this = cx.entity().downgrade();
        let checked = self.dont_show_again;

        // `Border.message-group`: the icon beside the message and the check box (row spacing 14, column spacing 16).
        let card = div()
            .p(px(14.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(8.0))
            .flex()
            .gap(px(16.0))
            .child(div().flex_none().child(icon(glyph, 32.0, color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    // The message's row is as tall as its text.
                    .child(sharex_ui::size_to_content::text_block(15.0, lh).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(self.texts.message.clone())))
                    .child(sharex_ui::form::check_box("dont-show-again", self.texts.dont_show_again, checked, true, &p, move |on, _, cx| {
                        let _ = this.update(cx, |v, cx| {
                            v.dont_show_again = on;
                            cx.notify();
                        });
                    })
                    // A plain `CheckBox` in a grid row: 32 high, without the settings rows' 1px margin.
                    .my(px(0.0))),
            );

        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(7.0))
            .child(compact("confirm", self.texts.confirm, true, &p).on_click(cx.listener(|this, _, window, cx| this.close(true, window, cx))))
            .child(compact("cancel", self.texts.cancel, false, &p).on_click(cx.listener(|this, _, window, cx| this.close(false, window, cx))));

        let height = self.height.clone();
        let fit = self.fit.clone();
        div()
            .id("upload-confirmation-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(lh))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .relative()
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(measure(self.height.clone()))
                    .child(card)
                    .child(buttons)
                    .child(
                        gpui::canvas(
                            move |_, window, _| {
                                let h = height.get();
                                let fit = fit;
                                if h > 0.0 && fit.borrow().needs(h, window) {
                                    window.on_next_frame(move |window, cx| fit_window(&fit, h, Placement::CenterScreen, window, cx));
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prompts asked for at launch (`sharex -silent <folder>`) open in the order asked, before the platform's first
    /// callback, which on X11 runs with GPUI's client borrowed (#1277). The test platform can't open windows, so each
    /// prompt answers Cancel and the queue moves on to the next.
    #[test]
    fn prompts_asked_at_launch_open_in_order_before_a_borrowed_platform_callback() {
        let (platform, opened, borrowed) = crate::sys::test_platform::SilentStartupPlatform::with_borrowed_callback();
        let application = gpui::Application::with_platform(platform);
        // Stands for GPUI's window callback, which runs an update and so flushes whatever effects wait.
        application.on_reopen(sharex_ui::launch::flush_effects);
        let answers = Rc::new(RefCell::new(Vec::new()));
        let answers_in = answers.clone();
        sharex_ui::launch::run_on(application, move |cx| {
            for kind in [Kind::MultiUpload(12), Kind::LargeFile, Kind::MultiUpload(30)] {
                let answer = ask(kind, cx);
                let answers = answers_in.clone();
                cx.spawn(async move |_| {
                    if let Ok(answer) = answer.recv().await {
                        answers.borrow_mut().push((kind, answer.confirmed));
                    }
                })
                .detach();
            }
        });
        assert_eq!(borrowed.borrow().as_slice(), &[] as &[&str], "display reads or windows inside the borrowed callback");
        let multi = Kind::MultiUpload(12).texts().title;
        let large = Kind::LargeFile.texts().title;
        assert_eq!(opened.borrow().as_slice(), &[multi.clone(), large, multi]);
        assert_eq!(
            answers.borrow().as_slice(),
            &[(Kind::MultiUpload(12), false), (Kind::LargeFile, false), (Kind::MultiUpload(30), false)]
        );
    }

    /// The same prompts started the way GPUI starts a launch callback, without [`sharex_ui::launch::run_on`], were left
    /// for the platform's first callback: the panic of #1277 on X11. GPUI Fast opens a window from a task, which runs
    /// after that callback, so the window no longer opens inside it.
    #[test]
    fn without_the_launch_flush_prompts_still_open_after_a_borrowed_platform_callback() {
        let (platform, opened, borrowed) = crate::sys::test_platform::SilentStartupPlatform::with_borrowed_callback();
        let application = gpui::Application::with_platform(platform);
        application.on_reopen(sharex_ui::launch::flush_effects);
        application.run(|cx| drop(ask(Kind::MultiUpload(12), cx)));
        assert_eq!(opened.borrow().len(), 1);
        assert!(!borrowed.borrow().contains(&"open_window"), "{:?}", borrowed.borrow());
    }

    #[test]
    fn the_large_file_limit_follows_the_units() {
        assert_eq!(large_file_limit(100, false), Some(100_000_000));
        assert_eq!(large_file_limit(100, true), Some(104_857_600));
        // 0 turns the warning off; a negative value too.
        assert_eq!(large_file_limit(0, true), None);
        assert_eq!(large_file_limit(-5, false), None);
    }

    #[test]
    fn only_more_than_ten_files_ask() {
        assert!(!needs_multi_upload_confirmation(10, true));
        assert!(needs_multi_upload_confirmation(11, true));
        assert!(!needs_multi_upload_confirmation(11, false));
    }

    #[test]
    fn the_message_names_the_file_count() {
        let texts = Kind::MultiUpload(12).texts();
        assert!(texts.message.contains("12"), "{}", texts.message);
        assert!(!texts.message.contains("{0}"));
        assert_eq!(Kind::LargeFile.texts().confirm, tr(m::LargeFileUploadWarningWindow_Continue));
    }

    #[test]
    fn fifo_queue_serializes_concurrent_confirmations() {
        let mut queue = FifoQueue::default();
        assert_eq!(queue.enqueue(Kind::MultiUpload(12)), Some(Kind::MultiUpload(12)));
        assert_eq!(queue.enqueue(Kind::LargeFile), None);
        assert_eq!(queue.enqueue(Kind::MultiUpload(15)), None);

        assert_eq!(queue.finish_current(), Some(Kind::LargeFile));
        assert_eq!(queue.finish_current(), Some(Kind::MultiUpload(15)));
        assert_eq!(queue.finish_current(), None);
        assert_eq!(queue.enqueue(Kind::LargeFile), Some(Kind::LargeFile));
    }
}
