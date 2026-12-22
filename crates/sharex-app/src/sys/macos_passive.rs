//! Windows that only show something over another app's window on macOS (the lime border around a Scrolling capture
//! region, the screen recording border): on Windows they are `WS_EX_TRANSPARENT` popups that never take the keyboard
//! (`ApplyNativeFrameRegion`). GPUI's pop-up is a non-activating panel that can become key, and AppKit makes it key
//! when ShareX's region overlay closes under it, as the panel is then ShareX's front window: the keys Scrolling
//! capture sends (Down arrow, Page down) then went to the border, not to the window being captured, which never
//! scrolled. Such a window now lets the pointer through, and whenever it becomes key it is ordered out and in again,
//! which hands the keyboard back to the active app without taking it again.

use super::macos_front::ns_window;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, MainThreadMarker};
use objc2_app_kit::NSWindow;
use objc2_foundation::NSString;
use std::cell::RefCell;
use std::ptr::NonNull;

thread_local! {
    /// The observers of each passive window, by window number, removed when it closes.
    static OBSERVERS: RefCell<Vec<(isize, Vec<Retained<AnyObject>>)>> = const { RefCell::new(Vec::new()) };
    /// The windows waiting for the button to be let go before they give the keyboard back, the monitors (global and
    /// local, those AppKit gave) that wait for it, and the timer that checks for a release they miss.
    static WAITING: RefCell<Waiting> =
        const { RefCell::new(Waiting { windows: Vec::new(), monitors: None, timer: None }) };
}

struct Waiting {
    windows: Vec<isize>,
    monitors: Option<Vec<Retained<AnyObject>>>,
    /// Checks for a release neither monitor sees, while anything waits.
    timer: Option<Retained<AnyObject>>,
}

/// How often the timer checks whether the buttons are up, in seconds.
const RELEASE_CHECK_INTERVAL: f64 = 0.1;

unsafe extern "C" {
    /// Foundation's `NSRunLoopCommonModes`. Run loops recognise the common modes by this constant's pointer, not by its
    /// text: a string with the same text names a mode of its own that nothing runs.
    static NSRunLoopCommonModes: &'static NSString;
}

/// `NSEventMaskLeftMouseUp`, `NSEventMaskRightMouseUp` and `NSEventMaskOtherMouseUp`.
const BUTTON_UP_MASK: u64 = (1 << 2) | (1 << 4) | (1 << 26);

/// Keeps `window` from taking the keyboard or the pointer: the pointer goes through it, and it gives up the keyboard
/// whenever it gets it, so the keys go to the active app's window under it.
pub fn keep_keyboard_off(window: &gpui::Window) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(ns_window) = ns_window(window, mtm) else { return };
    ns_window.setIgnoresMouseEvents(true);
    let number = ns_window.windowNumber();
    if OBSERVERS.with_borrow(|o| o.iter().any(|e| e.0 == number)) {
        return;
    }
    let center: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let give_back = RcBlock::new(move |_: NonNull<AnyObject>| {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        if let Some(w) = app.windowWithWindowNumber(number)
            && w.isKeyWindow()
        {
            give_back_keyboard(&w);
        }
    });
    let forget = RcBlock::new({
        let center = center.clone();
        move |_: NonNull<AnyObject>| {
            let observers = OBSERVERS.with_borrow_mut(|o| o.iter().position(|e| e.0 == number).map(|i| o.swap_remove(i).1));
            // This block's own observer is the last token (`tokens` below), so it is removed after the others, as the
            // last thing the block does; removing an observer while its notification is delivered is allowed.
            for token in observers.into_iter().flatten() {
                // SAFETY: a token `addObserverForName:` returned, removed once, as its entry was taken.
                let () = unsafe { msg_send![&*center, removeObserver: &*token] };
            }
        }
    });
    let observe = |name: &str, block: &RcBlock<dyn Fn(NonNull<AnyObject>)>| -> Retained<AnyObject> {
        let name = NSString::from_str(name);
        // SAFETY: the window is live and on the main thread; the block is copied by the center and called on the
        // posting (main) thread, as no queue is given.
        unsafe { msg_send![&*center, addObserverForName: &*name, object: &*ns_window, queue: std::ptr::null::<AnyObject>(), usingBlock: &**block] }
    };
    // `forget`'s own token goes last: it removes the tokens in this order.
    let tokens = vec![observe("NSWindowDidBecomeKeyNotification", &give_back), observe("NSWindowWillCloseNotification", &forget)];
    OBSERVERS.with_borrow_mut(|o| o.push((number, tokens)));
    if ns_window.isKeyWindow() {
        give_back_keyboard(&ns_window);
    }
}

/// Ordered out, the key window hands the keyboard back to the active app; ordered in again without being made key,
/// it shows as it did. While a button is held (a click on the window made it key, as a press on the recorder bar does)
/// it waits until the button is let go: ordered out, the window would lose the press, and a drag by the bar's timer
/// stopped after its first moves (#1632). The release is watched in ShareX and in other apps (a drag in another app
/// can be under way when the window becomes key), and the window is ordered out and in on the main queue after it, once
/// the window has had the button-up event. A release neither monitor sees (AppKit's own tracking of a menu, a control or
/// a window drag takes the events before a local monitor; a global monitor added just after a release elsewhere misses
/// it) is caught by a timer that checks the buttons every tenth of a second while anything waits.
fn give_back_keyboard(window: &NSWindow) {
    // SAFETY: a class method with no arguments returning an integer.
    let pressed: usize = unsafe { msg_send![objc2::class!(NSEvent), pressedMouseButtons] };
    if pressed == 0 {
        // A release the monitors missed leaves nothing waiting.
        let waiting = stop_waiting();
        window.orderOut(None);
        window.orderFrontRegardless();
        hand_back_later(waiting.into_iter().filter(|n| *n != window.windowNumber()).collect());
        return;
    }
    let number = window.windowNumber();
    let watching = WAITING.with_borrow_mut(|w| {
        if !w.windows.contains(&number) {
            w.windows.push(number);
        }
        w.timer.is_some()
    });
    if watching {
        return;
    }
    let global = RcBlock::new(|_: NonNull<AnyObject>| hand_back_later(stop_waiting()));
    let local = RcBlock::new(|event: NonNull<AnyObject>| -> *mut AnyObject {
        hand_back_later(stop_waiting());
        event.as_ptr()
    });
    // SAFETY: AppKit copies the blocks and calls them on the main thread; the monitors are kept until `stop_waiting`
    // removes them. Mouse events need no Accessibility permission for a global monitor.
    let global: Option<Retained<AnyObject>> =
        unsafe { msg_send![objc2::class!(NSEvent), addGlobalMonitorForEventsMatchingMask: BUTTON_UP_MASK, handler: &*global] };
    let local: Option<Retained<AnyObject>> =
        unsafe { msg_send![objc2::class!(NSEvent), addLocalMonitorForEventsMatchingMask: BUTTON_UP_MASK, handler: &*local] };
    let monitors: Vec<Retained<AnyObject>> = global.into_iter().chain(local).collect();
    // The buttons' state is the hardware's, which can be up before the button-up event reaches the window: the timer
    // hands back only when they are up on two checks in a row, by when the window has had the event.
    let up_before = std::cell::Cell::new(false);
    let check = RcBlock::new(move |_: NonNull<AnyObject>| {
        // SAFETY: a class method with no arguments returning an integer.
        let pressed: usize = unsafe { msg_send![objc2::class!(NSEvent), pressedMouseButtons] };
        if pressed != 0 {
            up_before.set(false);
        } else if up_before.replace(true) {
            hand_back_later(stop_waiting());
        }
    });
    // SAFETY: the timer copies the block and runs it on the main run loop, in the common modes so that it also runs
    // while AppKit tracks a menu or a drag; the run loop retains it until `stop_waiting` invalidates it.
    let timer: Retained<AnyObject> = unsafe {
        let timer: Retained<AnyObject> = msg_send![objc2::class!(NSTimer), timerWithTimeInterval: RELEASE_CHECK_INTERVAL, repeats: true, block: &*check];
        let run_loop: Retained<AnyObject> = msg_send![objc2::class!(NSRunLoop), mainRunLoop];
        let () = msg_send![&*run_loop, addTimer: &*timer, forMode: NSRunLoopCommonModes];
        timer
    };
    WAITING.with_borrow_mut(|w| {
        // None when AppKit gave neither monitor; the timer still catches the release.
        w.monitors = (!monitors.is_empty()).then_some(monitors);
        w.timer = Some(timer);
    });
}

/// Removes the monitors waiting for the release, and returns the windows that were waiting.
fn stop_waiting() -> Vec<isize> {
    let (windows, monitors, timer) =
        WAITING.with_borrow_mut(|w| (std::mem::take(&mut w.windows), w.monitors.take(), w.timer.take()));
    for monitor in monitors.into_iter().flatten() {
        // SAFETY: a monitor `addGlobalMonitor…` or `addLocalMonitor…` returned, removed once as it was taken.
        let () = unsafe { msg_send![objc2::class!(NSEvent), removeMonitor: &*monitor] };
    }
    if let Some(timer) = timer {
        // SAFETY: the timer added above, invalidated once as it was taken; invalidating it from its own block is
        // allowed.
        let () = unsafe { msg_send![&*timer, invalidate] };
    }
    windows
}

/// Orders each of `windows` out and in on the main queue, if it is still open, shown and key by then: a window GPUI
/// closes in the meantime (its close also runs on the main queue) is looked up by number and left alone.
fn hand_back_later(windows: Vec<isize>) {
    if windows.is_empty() {
        return;
    }
    let block = RcBlock::new(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        for &number in &windows {
            if let Some(w) = app.windowWithWindowNumber(number)
                && w.isVisible()
                && w.isKeyWindow()
            {
                w.orderOut(None);
                w.orderFrontRegardless();
            }
        }
    });
    // SAFETY: the main operation queue copies the block and runs it on the main thread.
    unsafe {
        let queue: Retained<AnyObject> = msg_send![objc2::class!(NSOperationQueue), mainQueue];
        let () = msg_send![&*queue, addOperationWithBlock: &*block];
    }
}
