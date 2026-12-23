//! The events a drop target has read from the system and its window has not handled yet (`windows_drop`,
//! `macos_drop`). The system calls the target while the app may be in use, so the target queues each event and a task
//! hands them to the window's handler.

use crate::drop_target::DropEvent;
use gpui::App;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::task::{Poll, Waker};

/// The events a drop target has seen and its window has not handled yet. Only the UI thread uses it.
#[derive(Default)]
pub(crate) struct Queue {
    events: RefCell<VecDeque<DropEvent>>,
    waker: Cell<Option<Waker>>,
    closed: Cell<bool>,
}

impl Queue {
    pub(crate) fn push(&self, event: DropEvent) {
        self.events.borrow_mut().push_back(event);
        if let Some(w) = self.waker.take() {
            w.wake();
        }
    }

    pub(crate) fn close(&self) {
        self.closed.set(true);
        if let Some(w) = self.waker.take() {
            w.wake();
        }
    }

    /// Hands the events to `on_event` from a task as they come, until the target is gone.
    pub(crate) fn serve(self: Rc<Self>, cx: &App, on_event: impl Fn(DropEvent, &mut App) + 'static) {
        cx.spawn(async move |cx| {
            while let Some(event) = self.next().await {
                cx.update(|cx| on_event(event, cx));
            }
        })
        .detach();
    }

    /// The next event, or `None` once the target is gone and every event was handled.
    pub(super) async fn next(&self) -> Option<DropEvent> {
        std::future::poll_fn(|cx| {
            if let Some(e) = self.events.borrow_mut().pop_front() {
                return Poll::Ready(Some(e));
            }
            if self.closed.get() {
                return Poll::Ready(None);
            }
            self.waker.set(Some(cx.waker().clone()));
            Poll::Pending
        })
        .await
    }
}
