//! The screen recording window over the region being recorded on macOS (#1629): it covers the region, and on Windows
//! the region is cut out of it, so clicks and keys reach the app being recorded. AppKit has no window shape for the
//! pointer, so the window lets the pointer through (`ignoresMouseEvents`) except while it is over the parts that are
//! kept (the recorder bar). The pointer is followed with event monitors (the global one sees moves over other apps'
//! windows, the local one over ShareX's own) and on each redraw, which runs at about 20 Hz while recording.

use super::macos_front::ns_window;
use block2::RcBlock;
use gpui::{Bounds, Pixels, point, px};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSWindow};
use objc2_foundation::{NSPoint, NSString};
use std::cell::RefCell;
use std::ptr::NonNull;

/// `NSEventMaskMouseMoved`, the three dragged masks, and the three button up masks (a drag that left the bar ends).
const MOVED_MASK: u64 = (1 << 5) | (1 << 6) | (1 << 7) | (1 << 27) | (1 << 2) | (1 << 4) | (1 << 26);

struct Kept {
    number: isize,
    /// In the window's points, from its top left.
    keep: Vec<Bounds<Pixels>>,
    close_token: Retained<AnyObject>,
}

#[derive(Default)]
struct State {
    windows: Vec<Kept>,
    /// The global and local monitors (those AppKit gave), while any window is kept.
    monitors: Option<Vec<Retained<AnyObject>>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Lets the pointer go through `window` except over `keep` (in the window's coordinates).
pub fn pass_pointer_except(window: &gpui::Window, keep: &[Bounds<Pixels>]) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(ns_window) = ns_window(window, mtm) else { return };
    let number = ns_window.windowNumber();
    let known = STATE.with_borrow_mut(|s| match s.windows.iter_mut().find(|k| k.number == number) {
        Some(k) => {
            if k.keep != keep {
                k.keep = keep.to_vec();
            }
            true
        }
        None => false,
    });
    if !known {
        let close_token = observe_close(&ns_window, number);
        STATE.with_borrow_mut(|s| s.windows.push(Kept { number, keep: keep.to_vec(), close_token }));
        ensure_monitors();
    }
    update(&ns_window, keep);
}

/// Sets whether `window` takes the pointer from where it is now.
fn update(window: &NSWindow, keep: &[Bounds<Pixels>]) {
    // SAFETY: a class method with no arguments returning a plain struct.
    let mouse: NSPoint = unsafe { msg_send![objc2::class!(NSEvent), mouseLocation] };
    let frame = window.frame();
    // Screen points have their origin at the bottom left; the window's content has its own at the top left.
    let local = point(px((mouse.x - frame.origin.x) as f32), px((frame.origin.y + frame.size.height - mouse.y) as f32));
    let ignore = !keep.iter().any(|b| b.contains(&local));
    // Not while a button is held: a drag that started on the bar (the timer moves the region) leaves it, and the
    // window keeps the pointer until the button is let go.
    // SAFETY: a class method with no arguments returning an integer.
    let pressed: usize = unsafe { msg_send![objc2::class!(NSEvent), pressedMouseButtons] };
    if ignore && pressed != 0 {
        return;
    }
    if window.ignoresMouseEvents() != ignore {
        window.setIgnoresMouseEvents(ignore);
    }
}

fn update_all() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let windows: Vec<(isize, Vec<Bounds<Pixels>>)> =
        STATE.with_borrow(|s| s.windows.iter().map(|k| (k.number, k.keep.clone())).collect());
    for (number, keep) in windows {
        if let Some(w) = app.windowWithWindowNumber(number) {
            update(&w, &keep);
        }
    }
}

fn ensure_monitors() {
    if STATE.with_borrow(|s| s.monitors.is_some()) {
        return;
    }
    let global = RcBlock::new(|_: NonNull<AnyObject>| update_all());
    let local = RcBlock::new(|event: NonNull<AnyObject>| -> *mut AnyObject {
        update_all();
        event.as_ptr()
    });
    // SAFETY: AppKit copies the blocks and calls them on the main thread; the returned monitors are kept until
    // `removeMonitor:` below.
    let global: Option<Retained<AnyObject>> =
        unsafe { msg_send![objc2::class!(NSEvent), addGlobalMonitorForEventsMatchingMask: MOVED_MASK, handler: &*global] };
    let local: Option<Retained<AnyObject>> =
        unsafe { msg_send![objc2::class!(NSEvent), addLocalMonitorForEventsMatchingMask: MOVED_MASK, handler: &*local] };
    let monitors: Vec<Retained<AnyObject>> = global.into_iter().chain(local).collect();
    STATE.with_borrow_mut(|s| s.monitors = Some(monitors));
}

fn observe_close(window: &NSWindow, number: isize) -> Retained<AnyObject> {
    let center: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let forget = RcBlock::new({
        let center = center.clone();
        move |_: NonNull<AnyObject>| {
            let (token, monitors) = STATE.with_borrow_mut(|s| {
                let token = s.windows.iter().position(|k| k.number == number).map(|i| s.windows.swap_remove(i).close_token);
                let monitors = if s.windows.is_empty() { s.monitors.take() } else { None };
                (token, monitors)
            });
            for monitor in monitors.into_iter().flatten() {
                // SAFETY: a monitor `addGlobalMonitor…` or `addLocalMonitor…` returned, removed once as it was taken.
                let () = unsafe { msg_send![objc2::class!(NSEvent), removeMonitor: &*monitor] };
            }
            // This block's own observer last, as removing it may release the block.
            if let Some(token) = token {
                // SAFETY: the token `addObserverForName:` returned, removed once as its entry was taken.
                let () = unsafe { msg_send![&*center, removeObserver: &*token] };
            }
        }
    });
    let name = NSString::from_str("NSWindowWillCloseNotification");
    // SAFETY: the window is live and on the main thread; the center copies the block and calls it on the posting
    // (main) thread, as no queue is given.
    unsafe {
        msg_send![&*center, addObserverForName: &*name, object: window, queue: std::ptr::null::<AnyObject>(), usingBlock: &*forget]
    }
}
