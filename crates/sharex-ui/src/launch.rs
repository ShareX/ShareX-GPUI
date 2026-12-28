//! Starting the GPUI application so that nothing queued at launch is left for a platform callback to run (#1277).
//!
//! GPUI calls the launch callback of `Application::run` outside its `App::update`, so the effects queued there
//! (`cx.defer`, notifications, events) wait in the effect queue until the next update flushes it. That update can
//! come from inside a platform callback. On Linux, GPUI hands the desktop portal's window button layout to every
//! window while its X11 or Wayland client state is mutably borrowed (`X11WindowStatePtr::set_button_layout`), and the
//! window's callback runs an update: a deferred job flushed there that opens a window or reads the displays
//! (`cx.primary_display()`, `cx.displays()`) borrows that state again and panics with "RefCell already mutably
//! borrowed". `sharex -silent <folder>` opening the upload confirmation, and `-silent -PhotoEditor` and `-PixelEditor`
//! opening their editors, did that at start-up when the portal's answer came in before anything else updated the app.
//!
//! [`run`] flushes the queue as the launch callback returns, while no platform state is borrowed, so the jobs queued at
//! launch run in the order they were queued, right after it, on every platform. While ShareX runs, the other paths that
//! queue effects (window events, foreground tasks, observers) run inside an update, which flushes the queue when it
//! ends; GPUI's quit observers run outside one, but GPUI flushes what they queue as it shuts down.

use gpui::{App, AppContext as _, Application};

/// Runs the ShareX GPUI application ([`crate::application`]): `launch` starts it, and the effects it queued are flushed
/// before the launch callback returns ([`flush_effects`]).
pub fn run(launch: impl 'static + FnOnce(&mut App)) {
    run_on(crate::application(), launch)
}

/// What macOS asks of a running app outside its windows. Other systems start the program again with arguments instead.
pub struct Requests {
    /// To open files or addresses (their URIs): one was double clicked, chosen for ShareX with Open With, or dropped on its
    /// icon in the Dock. One that ShareX is started for comes right after the launch.
    pub open: fn(Vec<String>),
    /// To show itself: it was started again, or its icon in the Dock was clicked, and it has no window on the screen.
    pub reopen: fn(),
    /// To end, by Quit in the Dock's menu, a logout or a shutdown: whether it may now. It is asked when the app quits by
    /// itself too.
    pub quit: fn(&mut App) -> bool,
}

/// [`run`], answering `requests` too.
pub fn run_with_requests(requests: Requests, launch: impl 'static + FnOnce(&mut App)) {
    let application = crate::application();
    application.on_open_urls(requests.open);
    application.on_reopen(move |_| (requests.reopen)());
    run_on(application, move |cx| {
        #[cfg(target_os = "macos")]
        crate::sys::macos_quit::answer(requests.quit, cx);
        launch(cx);
    })
}

/// [`run`] on a given application, for tests with their own platform.
pub fn run_on(application: Application, launch: impl 'static + FnOnce(&mut App)) {
    application.run(move |cx| {
        launch(cx);
        flush_effects(cx);
    });
}

/// Runs the effects queued so far (`cx.defer` callbacks, notifications, events) now, when called outside an update; inside
/// one it does nothing more, as that update flushes them when it ends.
///
/// GPUI has no public call for it: creating an entity runs inside `App::update`, and the outermost update flushes the
/// queue as it finishes.
pub fn flush_effects(cx: &mut App) {
    drop(cx.new(|_| ()));
}
