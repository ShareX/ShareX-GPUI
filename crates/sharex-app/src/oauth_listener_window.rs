//! `OAuthListenerWindow`: the small window C# shows while a browser sign-in waits for the provider to redirect back to
//! ShareX ("Waiting for authorization in your browser to complete.", an indeterminate bar and Cancel). Cancel, Escape or
//! closing the window stops the sign-in; the sign-in closes the window when it ends, whichever way.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    div, prelude::FluentBuilder as _, px, App, AppContext as _, Context, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, WindowHandle,
};
use sharex_l10n::{tr, uploaders as u};
use sharex_ui::border::ScaledBorder as _;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::{content_text, hsla, Theme};

use crate::dialog_style::dialog_button;

/// `Width="500"`, `SizeToContent="Height"`: the height it opens at before it is fitted to the card and the button.
const WIDTH: f32 = 500.0;
const GUESSED_HEIGHT: f32 = 160.0;

/// The open window: [`Waiting::finish`] closes it once the sign-in has ended.
pub struct Waiting {
    /// The window once it has opened (GPUI opens it asynchronously).
    handle: Rc<Cell<Option<WindowHandle<OAuthListenerWindow>>>>,
    done: Rc<Cell<bool>>,
}

impl Waiting {
    /// Closes the window without cancelling: the sign-in ended on its own.
    pub fn finish(self, cx: &mut App) {
        self.done.set(true);
        if let Some(handle) = self.handle.get() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

pub struct OAuthListenerWindow {
    opened: Instant,
    focus: FocusHandle,
    done: Rc<Cell<bool>>,
    on_cancel: Rc<dyn Fn(&mut App)>,
    /// The sign-in's cancel flag: set by anything else that stops it (Disconnect, the settings window closing), which
    /// closes this window too.
    cancelled: Arc<AtomicBool>,
}

/// Opens the window for the sign-in that `cancelled` stops. `on_cancel` runs once if the user cancels or closes it
/// before [`Waiting::finish`].
pub fn open(cancelled: Arc<AtomicBool>, on_cancel: impl Fn(&mut App) + 'static, cx: &mut App) -> Waiting {
    let done = Rc::new(Cell::new(false));
    let title = SharedString::from(tr(u::OAuthListenerWindow_ShareX_Authorization));
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(WIDTH), px(GUESSED_HEIGHT)), cx);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        // `MinWidth="420"`; `CanResize="False"`.
        window_min_size: Some(gpui::size(px(420.0), px(100.0))),
        is_resizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let on_cancel: Rc<dyn Fn(&mut App)> = Rc::new(on_cancel);
    let view_done = done.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let view_cancel = on_cancel.clone();
        let close_done = view_done.clone();
        // Closing the window with its close button cancels as Cancel does (`OnClosed` disposes the listener).
        window.on_window_should_close(cx, move |_, cx| {
            if !close_done.replace(true) {
                view_cancel(cx);
            }
            true
        });
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            OAuthListenerWindow { opened: Instant::now(), focus, done: view_done, on_cancel, cancelled }
        })
    });
    let handle = Rc::new(Cell::new(None));
    let (opened_handle, opened_done) = (handle.clone(), done.clone());
    sharex_ui::when_open(opened, cx, move |opened, cx| match opened {
        // The sign-in ended before the window opened.
        Ok(handle) if opened_done.get() => {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        Ok(handle) => {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            opened_handle.set(Some(handle));
        }
        Err(e) => log::error!("opening the OAuth listener window failed: {e:#}"),
    });
    Waiting { handle, done }
}

impl OAuthListenerWindow {
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.done.replace(true) {
            (self.on_cancel)(cx);
        }
        crate::dialog_style::close(window, cx);
    }
}

impl Render for OAuthListenerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        if self.cancelled.load(Ordering::Relaxed) && !self.done.replace(true) {
            crate::dialog_style::close(window, cx);
        }
        let theme = Theme::get(cx);
        let (p, font_family, line_height) = (theme.palette.clone(), theme.font_family, theme.line_height);
        // The card's content width: the window less its 16 margin, the card's 1px border and its 16 padding.
        let bar_width = f32::from(window.viewport_size().width) - 2.0 * (16.0 + 1.0 + 16.0);
        let card = div()
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(8.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(u::OAuthListenerWindow_Waiting_for_authorization_in_your_browser_to_complete))))
            .child(sharex_ui::progress::indeterminate_bar_width(self.opened.elapsed(), bar_width, 5.0, &p, window));
        let cancel = content_text(dialog_button("cancel", tr(u::OAuthListenerWindow_Cancel), 96.0, false, true, &p).h(px(32.0)))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)));
        div()
            .id("oauth-listener")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // `IsCancel="True"`: Escape presses Cancel.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    this.cancel(window, cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(card)
                    .child(div().flex().justify_end().child(cancel))
                    .child(sharex_ui::dialog::size_to_content()),
            )
    }
}
