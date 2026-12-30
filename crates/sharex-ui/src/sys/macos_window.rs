//! Window operations GPUI does not offer, on macOS ([`super::native`]): keeping a window above the others, closing
//! one as its close button does, resizing one about its centre, and the Edit menu's Undo and Redo in the system's own
//! panels.

use super::macos_dialogs::ns_window;
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSFloatingWindowLevel, NSNormalWindowLevel, NSWindow, NSWindowAnimationBehavior, NSWindowLevel, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize};

/// What a titled window's frame adds above its client area, in points: AppKit's frame for a content rectangle with the
/// style of a ShareX dialog (title, close and minimise buttons), less the rectangle. 0 when AppKit isn't asked from the
/// main thread.
pub(super) fn title_bar_height() -> f32 {
    let Some(mtm) = MainThreadMarker::new() else { return 0.0 };
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, 100.0));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    let frame = NSWindow::frameRectForContentRect_styleMask(content, style, mtm);
    (frame.size.height - content.size.height).max(0.0) as f32
}

/// Gives `window` a maximum content size in points (`setContentMaxSize:`), as Avalonia's `MaxWidth` and `MaxHeight`:
/// dragging an edge and the zoom button both keep to it. A maximum under the window's `contentMinSize` (GPUI's
/// `window_min_size`) is raised to it, as the minimum wins in Avalonia. False off the main thread or before the window
/// has an AppKit window.
pub(super) fn set_max_size(window: &gpui::Window, width: f32, height: f32) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    let min = ns_window.contentMinSize();
    let (w, h) = max_size_at_least((width as f64, height as f64), (min.width, min.height));
    ns_window.setContentMaxSize(NSSize::new(w, h));
    true
}

/// A maximum size of `max`, never under `min`, never negative (NaN counts as 0) and at most `FLT_MAX`, the "no maximum"
/// AppKit itself uses (an infinite size isn't one AppKit's geometry takes).
fn max_size_at_least(max: (f64, f64), min: (f64, f64)) -> (f64, f64) {
    let at_least = |v: f64, floor: f64| (if v.is_nan() { floor } else { v.max(floor) }).max(0.0).min(f32::MAX as f64);
    (at_least(max.0, min.0), at_least(max.1, min.1))
}

/// The window's number in the window server, which names it as an owner for [`attach_to_owner`]; `None` off the main
/// thread or before it has an AppKit window.
pub(super) fn window_number(window: &gpui::Window) -> Option<isize> {
    let mtm = MainThreadMarker::new()?;
    Some(ns_window(window, mtm)?.windowNumber())
}

/// Makes `window` a child window of the window numbered `owner` (`addChildWindow:ordered:`), the macOS form of an owned
/// window: AppKit keeps it above its owner, whatever brings the owner forward. Without it, a dialog opened by a press
/// in its owner (a tool's message on the canvas) went behind the owner when the press ended, as AppKit brings the
/// clicked window forward then, though the dialog had the keyboard. A child moves with its owner.
///
/// A `modal` window (`ShowDialog(owner)`) on Windows disables its owner, so the owner can't be closed or minimised
/// under it; here the owner's own close and minimise buttons are turned off while it has a modal dialog
/// ([`OwnerButtons`]), as AppKit would otherwise take the dialog off screen with its owner and keep it there, still
/// open, while the owner is in the tray. A window C# shows with `Show(owner)` (the icon pack prompt) leaves its owner's
/// buttons alone, as there, and stays on screen when ShareX hides its owner ([`release_modeless_dialogs`]). A dialog
/// over an owner at a higher level (a pin, a toolbar kept on top) takes the owner's level, as Windows makes the dialog
/// of a topmost owner topmost, and follows it when the owner's level changes ([`follow_owner_level`]). When the dialog
/// closes it is taken off its owner (`removeChildWindow:`), since GPUI keeps a closed window
/// (`setReleasedWhenClosed: NO`) and AppKit doesn't say a closed child leaves its parent, and the owner's buttons come
/// back once its last modal dialog has gone. False when either has no AppKit window.
pub(super) fn attach_to_owner(window: &gpui::Window, owner: isize, modal: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(child) = ns_window(window, mtm) else { return false };
    let Some(parent) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(owner) else { return false };
    if parent == child {
        return false;
    }
    let own_level = child.level();
    DIALOG_LEVELS.with_borrow_mut(|levels| levels.push((child.windowNumber(), own_level)));
    if let Some(level) = raised_level(own_level, parent.level()) {
        child.setLevel(level);
    }
    // SAFETY: both are live windows of this app, on the main thread; `child` is not `parent` nor one of its ancestors
    // (it was just created for this dialog).
    unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    if modal {
        OwnerButtons::hold(&parent);
    } else {
        MODELESS.with_borrow_mut(|m| m.push(Modeless { number: child.windowNumber(), released_from: None, waiter: None }));
    }
    detach_on_close(&child, owner, modal);
    true
}

/// The level a dialog takes over its owner: the owner's, when the owner is above the dialog's own level.
fn raised_level(child: NSWindowLevel, parent: NSWindowLevel) -> Option<NSWindowLevel> {
    (parent > child).then_some(parent)
}

/// The level of a dialog whose own level is `own` over an owner at `owner`.
fn followed_level(own: NSWindowLevel, owner: NSWindowLevel) -> NSWindowLevel {
    raised_level(own, owner).unwrap_or(own)
}

thread_local! {
    /// The open dialogs attached to an owner, by window number, with the level each had of its own before it took its
    /// owner's.
    static DIALOG_LEVELS: std::cell::RefCell<Vec<(isize, NSWindowLevel)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// An open modeless dialog (`Show(owner)`).
struct Modeless {
    /// Its window number.
    number: isize,
    /// The owner it was taken off while that owner was hidden ([`release_modeless_dialogs`]), until it is back on it.
    released_from: Option<isize>,
    /// Its one wait for a window to come out of the Dock, or to be ordered in again, before it goes back on its owner
    /// ([`wait_to_reattach`]).
    waiter: Option<Observer>,
}

thread_local! {
    /// The open modeless dialogs.
    static MODELESS: std::cell::RefCell<Vec<Modeless>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Takes the modeless dialogs (`Show(owner)`, the icon pack prompt) off `window` before ShareX hides it, which on macOS
/// is a minimise ([`super::native::release_modeless_dialogs`]): AppKit takes a child window into the Dock with its
/// parent, and Windows leaves a window shown with `Show(owner)` on screen when its owner is hidden (it hides it only
/// when the owner is minimised). They go back on the owner when it comes out of the Dock. Modal dialogs stay, as their
/// owner can't be closed or minimised under them. An owner already in the Dock keeps them: AppKit ordered them out with
/// it, as Windows hides owned windows while their owner is minimised. False when the window has no AppKit window.
pub(super) fn release_modeless_dialogs(window: &gpui::Window) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(owner) = ns_window(window, mtm) else { return false };
    if owner.isMiniaturized() {
        return true;
    }
    let owner_number = owner.windowNumber();
    for child in owner.childWindows().iter().flat_map(|c| c.iter()) {
        let number = child.windowNumber();
        let modeless = MODELESS.with_borrow_mut(|m| m.iter_mut().find(|e| e.number == number).map(|e| e.released_from = Some(owner_number)).is_some());
        if modeless {
            owner.removeChildWindow(&child);
            wait_to_reattach(&owner, number);
        }
    }
    true
}

/// Waits for `window` (the dialog numbered `number`, or its owner) to come out of the Dock, or to be ordered in again
/// when it is hidden without being in the Dock, then tries again to put the dialog back on its owner ([`reattach`]). A
/// dialog has one such wait at a time: a new one replaces the last, and closing the dialog ends it
/// ([`detach_on_close`]).
fn wait_to_reattach(window: &NSWindow, number: isize) {
    // Closed meanwhile: nothing to wait for, so nothing is observed.
    if !MODELESS.with_borrow(|m| m.iter().any(|e| e.number == number)) {
        return;
    }
    // A window ordered out without being minimised never leaves the Dock; ordered in, its occlusion state changes.
    let name = if window.isMiniaturized() || window.isVisible() { "NSWindowDidDeminiaturizeNotification" } else { "NSWindowDidChangeOcclusionStateNotification" };
    let observer = observe_once(window, name, move |mtm| {
        MODELESS.with_borrow_mut(|m| m.iter_mut().filter(|e| e.number == number).for_each(|e| e.waiter = None));
        reattach(number, mtm);
    });
    let replaced = MODELESS.with_borrow_mut(|m| m.iter_mut().find(|e| e.number == number).map(|e| e.waiter.replace(observer)));
    if let Some(Some(old)) = replaced {
        old.cancel();
    }
}

/// Puts the dialog numbered `number` back on the owner [`release_modeless_dialogs`] took it off. While the owner is in
/// the Dock or hidden it waits for the owner, and while the dialog itself is in the Dock it waits for the dialog, so a
/// dialog minimised meanwhile goes back once both are on screen, however often either went away. A hidden dialog stays
/// off. Back on its owner it takes the owner's level again, or its own when that is higher ([`followed_level`]).
fn reattach(number: isize, mtm: MainThreadMarker) {
    let Some(owner_number) = MODELESS.with_borrow(|m| m.iter().find(|e| e.number == number).and_then(|e| e.released_from)) else { return };
    let app = NSApplication::sharedApplication(mtm);
    let (Some(owner), Some(child)) = (app.windowWithWindowNumber(owner_number), app.windowWithWindowNumber(number)) else { return };
    if owner.isMiniaturized() || !owner.isVisible() {
        return wait_to_reattach(&owner, number);
    }
    if child.isMiniaturized() {
        return wait_to_reattach(&child, number);
    }
    MODELESS.with_borrow_mut(|m| m.iter_mut().filter(|e| e.number == number).for_each(|e| e.released_from = None));
    if !child.isVisible() {
        return;
    }
    // SAFETY: both are live windows of this app, on the main thread; the dialog was this owner's child.
    unsafe { owner.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    if let Some(own) = DIALOG_LEVELS.with_borrow(|levels| levels.iter().find(|e| e.0 == number).map(|e| e.1)) {
        let wanted = followed_level(own, owner.level());
        if child.level() != wanted {
            child.setLevel(wanted);
        }
        follow_owner_level(&child);
    }
}

/// Gives the dialogs of `owner` (and theirs) the owner's new level, or their own when that is higher, as a dialog keeps
/// the level of an owner whose Stay on top is turned on or off while it is open.
fn follow_owner_level(owner: &NSWindow) {
    let Some(children) = owner.childWindows() else { return };
    let level = owner.level();
    for child in children.iter() {
        let own = DIALOG_LEVELS.with_borrow(|levels| levels.iter().find(|e| e.0 == child.windowNumber()).map(|e| e.1));
        let Some(own) = own else { continue };
        let wanted = followed_level(own, level);
        if child.level() != wanted {
            child.setLevel(wanted);
            follow_owner_level(&child);
        }
    }
}

/// `NSWindowCloseButton` and `NSWindowMiniaturizeButton`.
const OWNER_BUTTONS: [usize; 2] = [0, 1];

/// The owners whose close and minimise buttons are off while they have dialogs: by window number, how many dialogs
/// each has, and whether each button was on before.
#[derive(Default)]
struct OwnerButtons(Vec<(isize, usize, [bool; 2])>);

thread_local! {
    static OWNER_BUTTONS_HELD: std::cell::RefCell<OwnerButtons> = std::cell::RefCell::new(OwnerButtons::default());
}

impl OwnerButtons {
    /// Counts one more dialog on `number`; true when it is the first, so the buttons go off.
    fn add(&mut self, number: isize, enabled: impl FnOnce() -> [bool; 2]) -> bool {
        if let Some(entry) = self.0.iter_mut().find(|e| e.0 == number) {
            entry.1 += 1;
            return false;
        }
        self.0.push((number, 1, enabled()));
        true
    }

    /// Counts one dialog less on `number`; the buttons' earlier states once it was the last.
    fn remove(&mut self, number: isize) -> Option<[bool; 2]> {
        let pos = self.0.iter().position(|e| e.0 == number)?;
        self.0[pos].1 -= 1;
        (self.0[pos].1 == 0).then(|| self.0.swap_remove(pos).2)
    }

    fn hold(parent: &NSWindow) {
        let number = parent.windowNumber();
        let first = OWNER_BUTTONS_HELD.with_borrow_mut(|held| held.add(number, || OWNER_BUTTONS.map(|b| button_enabled(parent, b))));
        if first {
            for b in OWNER_BUTTONS {
                set_button_enabled(parent, b, false);
            }
        }
    }

    fn release(number: isize, mtm: MainThreadMarker) {
        let Some(before) = OWNER_BUTTONS_HELD.with_borrow_mut(|held| held.remove(number)) else { return };
        // The owner may have closed for good since.
        let Some(parent) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number) else { return };
        for (b, on) in OWNER_BUTTONS.into_iter().zip(before) {
            set_button_enabled(&parent, b, on);
        }
    }
}

fn button_enabled(window: &NSWindow, kind: usize) -> bool {
    // SAFETY: `standardWindowButton:` takes an `NSWindowButton` (an `NSUInteger`) and returns the button or nil.
    let button: *mut AnyObject = unsafe { msg_send![window, standardWindowButton: kind] };
    match unsafe { button.as_ref() } {
        Some(b) => unsafe { msg_send![b, isEnabled] },
        None => false,
    }
}

fn set_button_enabled(window: &NSWindow, kind: usize, on: bool) {
    // SAFETY: as in `button_enabled`; `setEnabled:` takes a `BOOL`.
    let button: *mut AnyObject = unsafe { msg_send![window, standardWindowButton: kind] };
    if let Some(b) = unsafe { button.as_ref() } {
        let () = unsafe { msg_send![b, setEnabled: on] };
    }
}

/// Takes `child` off its owner, numbered `owner`, as it closes (`NSWindowWillCloseNotification`), and gives the owner
/// its buttons back after its last modal dialog. The observer goes with it.
fn detach_on_close(child: &NSWindow, owner: isize, modal: bool) {
    let number = child.windowNumber();
    observe_once(child, "NSWindowWillCloseNotification", move |mtm| {
        let app = NSApplication::sharedApplication(mtm);
        if let Some(child) = app.windowWithWindowNumber(number)
            && let Some(parent) = child.parentWindow()
        {
            parent.removeChildWindow(&child);
        }
        DIALOG_LEVELS.with_borrow_mut(|levels| levels.retain(|e| e.0 != number));
        // Its wait for a window to come out of the Dock goes with it.
        let closed = MODELESS.with_borrow_mut(|m| m.iter().position(|e| e.number == number).map(|pos| m.swap_remove(pos)));
        if let Some(waiter) = closed.and_then(|e| e.waiter) {
            waiter.cancel();
        }
        if modal {
            OwnerButtons::release(owner, mtm);
        }
    });
}

/// A pending [`observe_once`].
struct Observer {
    center: Retained<AnyObject>,
    token: std::rc::Rc<std::cell::Cell<Option<Retained<AnyObject>>>>,
}

impl Observer {
    /// Stops observing before the notification comes; nothing once it has.
    fn cancel(&self) {
        if let Some(t) = self.token.take() {
            // SAFETY: the token `addObserverForName:` returned, removed once (the handler takes it first too).
            let () = unsafe { msg_send![&*self.center, removeObserver: &*t] };
        }
    }
}

/// Runs `f` on the main thread the first time `window` posts the notification `name`, then stops observing.
fn observe_once(window: &NSWindow, name: &str, f: impl Fn(MainThreadMarker) + 'static) -> Observer {
    let center: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let token: std::rc::Rc<std::cell::Cell<Option<Retained<AnyObject>>>> = Default::default();
    let handler = block2::RcBlock::new({
        let token = token.clone();
        let center = center.clone();
        move |_note: std::ptr::NonNull<AnyObject>| {
            // Taken first, so a notification `f` posts again doesn't run it twice.
            let Some(t) = token.take() else { return };
            // `f` runs before the observer goes, as removing it can release this block while it runs.
            if let Some(mtm) = MainThreadMarker::new() {
                f(mtm);
            }
            // SAFETY: the token `addObserverForName:` returned, removed once.
            let () = unsafe { msg_send![&*center, removeObserver: &*t] };
        }
    });
    let name = objc2_foundation::NSString::from_str(name);
    // SAFETY: a live window on the main thread; a nil queue runs the block on the posting (main) thread, and the centre
    // copies the block.
    let observer: Retained<AnyObject> = unsafe {
        msg_send![&*center, addObserverForName: &*name, object: window, queue: std::ptr::null::<AnyObject>(), usingBlock: &*handler]
    };
    token.set(Some(observer));
    Observer { center, token }
}

/// Moves the window's frame so its top left corner is at `(x, y)` in the coordinates of `gpui::Window::bounds` (top
/// left origin, y down, relative to the window's display). AppKit's origin is the bottom left of the primary screen
/// with y up, so the window's own frame is the reference: the corner moves by the difference between where GPUI says
/// the window is and where it is asked to be (x the same way, y the other). `setFrameTopLeftPoint:` is what GPUI itself
/// calls to put a new window at its origin. The move is made on the main thread's next turn, not now: AppKit tells GPUI
/// the window moved at once, and GPUI can't take that inside the update that is calling this (it would log "handling
/// move for window" and miss the move), as its own macOS `Window::resize` is spawned for the same reason. A resize asked
/// for after this one runs after it too, and keeps the corner.
pub(super) fn set_frame_origin(window: &gpui::Window, cx: &gpui::App, x: f64, y: f64) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    let now = window.bounds();
    let frame = ns_window.frame();
    let top_left = NSPoint::new(
        frame.origin.x + (x - f64::from(f32::from(now.origin.x))),
        frame.origin.y + frame.size.height - (y - f64::from(f32::from(now.origin.y))),
    );
    cx.foreground_executor()
        .spawn(async move {
            ns_window.setFrameTopLeftPoint(top_left);
        })
        .detach();
    true
}

/// Moves the window's frame so its top left corner is at `(x, y)` in the points of the display `display` (top left
/// origin, y down), as GPUI places a window it opens on a display: the corner is the display's `NSScreen` frame's top
/// left corner plus the offset, so a window moved onto another display lands on that one. Without that display's screen
/// it moves as [`set_frame_origin`] does, from where GPUI says the window is. On the main thread's next turn, as there.
pub(super) fn set_frame_origin_on_display(window: &gpui::Window, cx: &gpui::App, x: f64, y: f64, display: u64) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    let Some(screen) = screen(display) else { return set_frame_origin(window, cx, x, y) };
    // SAFETY: `screen` is a live `NSScreen`, on the main thread (`mtm`).
    let screen: NSRect = unsafe { msg_send![screen, frame] };
    let top_left = NSPoint::new(screen.origin.x + x, screen.origin.y + screen.size.height - y);
    cx.foreground_executor()
        .spawn(async move {
            ns_window.setFrameTopLeftPoint(top_left);
        })
        .detach();
    true
}

/// How much of the top of the display `display` (its `CGDirectDisplayID`) its camera housing hides, in points
/// (`safeAreaInsets`, macOS 12 and later): 0 without one, and off the main thread.
pub(super) fn obscured_top(display: u64) -> f32 {
    let Some(_mtm) = MainThreadMarker::new() else { return 0.0 };
    let Some(screen) = screen(display) else { return 0.0 };
    // SAFETY: `screen` is a live `NSScreen`, on the main thread, asked for the insets only when it has them.
    let top = unsafe {
        let has_insets: bool = msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
        if !has_insets {
            return 0.0;
        }
        let insets: NSEdgeInsets = msg_send![screen, safeAreaInsets];
        insets.top
    };
    if top.is_finite() { top.max(0.0) as f32 } else { 0.0 }
}

/// The `NSScreen` whose `NSScreenNumber` (its `CGDirectDisplayID`, GPUI's display id) is `display`. AppKit keeps it
/// while the main thread's turn lasts.
fn screen(display: u64) -> Option<*mut AnyObject> {
    // SAFETY: class and instance messages AppKit documents, on the main thread (the caller holds a marker); every
    // object is checked for nil before it is sent anything.
    unsafe {
        let screens: *mut AnyObject = msg_send![objc2::class!(NSScreen), screens];
        if screens.is_null() {
            return None;
        }
        let count: usize = msg_send![screens, count];
        let key = objc2_foundation::NSString::from_str("NSScreenNumber");
        for i in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            if screen.is_null() {
                continue;
            }
            let description: *mut AnyObject = msg_send![screen, deviceDescription];
            if description.is_null() {
                continue;
            }
            let number: *mut AnyObject = msg_send![description, objectForKey: &*key];
            if number.is_null() {
                continue;
            }
            let number: usize = msg_send![number, unsignedIntegerValue];
            if number as u64 == display {
                return Some(screen);
            }
        }
    }
    None
}

/// `Topmost` (Avalonia's `NSWindow.level`): the floating level keeps the window above normal windows without
/// activating it. A popup ShareX shows as a plain window (the Actions toolbar, a pinned image), which GPUI puts at the
/// pop-up menu level, comes down to the floating level too, so a kept-on-top window is at the same level however it
/// got there: opened that way or toggled off and on, as `Topmost` gives on Avalonia. Turning it off brings any window
/// above the normal level back to it, so those popups can go behind other windows (#1508).
pub(super) fn set_topmost(window: &gpui::Window, topmost: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    let level = ns_window.level();
    let number = ns_window.windowNumber();
    // A dialog's own level takes the change, even when it is at its owner's level already, so its owner's Stay on top
    // going off later brings it back to its own; it stays at least at its owner's.
    let own = DIALOG_LEVELS.with_borrow_mut(|levels| {
        levels.iter_mut().find(|e| e.0 == number).map(|e| {
            e.1 = topmost_level(e.1, topmost).unwrap_or(e.1);
            e.1
        })
    });
    let wanted = match (own, ns_window.parentWindow()) {
        (Some(own), Some(owner)) => dialog_topmost_level(level, own, owner.level()),
        _ => topmost_level(level, topmost),
    };
    if let Some(new_level) = wanted {
        ns_window.setLevel(new_level);
        follow_owner_level(&ns_window);
    }
    true
}

/// The level a dialog at `level` moves to when its own level becomes `own` under an owner at `owner`, or `None` when
/// it stays where it is.
fn dialog_topmost_level(level: NSWindowLevel, own: NSWindowLevel, owner: NSWindowLevel) -> Option<NSWindowLevel> {
    let wanted = followed_level(own, owner);
    (wanted != level).then_some(wanted)
}

/// Turns off the animation AppKit plays as the window closes (#1511). GPUI gives a pop-up the utility window's
/// behaviour, which fades it out, so a window that is closed is still on screen for a moment, and a screenshot taken
/// after it shows it. False, doing nothing, when the window has no AppKit window.
pub(super) fn close_without_animation(window: &gpui::Window) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    ns_window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    true
}

/// Gives a window's content `size` (points) with its centre where it was: a window that opened centred at a first
/// guess of its height and then sizes to its content stays centred. GPUI's `resize` (`setContentSize:`) keeps the top
/// left corner, which left the editors' dialogs (opened 140 points high) half their growth below the middle. Like
/// GPUI's, the frame changes on the run loop's next pass: AppKit tells GPUI of the new size at once, which must not
/// happen inside the GPUI update that asks for it. The new origin is kept on whole device pixels.
pub(super) fn resize_about_center(window: &gpui::Window, size: gpui::Size<gpui::Pixels>, cx: &gpui::App) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    let scale = f64::from(window.scale_factor());
    let (width, height) = (f64::from(f32::from(size.width)), f64::from(f32::from(size.height)));
    cx.foreground_executor()
        .spawn(async move {
            let content = ns_window.contentRectForFrameRect(ns_window.frame());
            let (x, y) = about_center((content.origin.x, content.origin.y, content.size.width, content.size.height), (width, height), scale);
            let frame = ns_window.frameRectForContentRect(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)));
            ns_window.setFrame_display(frame, true);
        })
        .detach();
    true
}

/// The origin of a `size` rectangle with the centre of `rect` (x, y, width, height), on whole device pixels at
/// `scale`. AppKit's origin is the bottom left corner, which doesn't change the centre.
fn about_center(rect: (f64, f64, f64, f64), size: (f64, f64), scale: f64) -> (f64, f64) {
    let snap = |v: f64| (v * scale).round() / scale;
    (snap(rect.0 + (rect.2 - size.0) / 2.0), snap(rect.1 + (rect.3 - size.1) / 2.0))
}

/// Cmd+W (#1531): `performClose:` to the key window, as a Window menu's Close item sends it, which clicks the close
/// button; a window without one (`NSWindowStyleMaskClosable`), or whose button is off while it has a modal dialog
/// ([`OwnerButtons`]), is left alone rather than beep. AppKit asks GPUI's
/// `windowShouldClose:`, which runs the window's `on_window_should_close` inside GPUI's app borrow, and this is called
/// from a key binding inside that borrow too, so the close is sent on the run loop's next pass instead of now.
pub(super) fn perform_close_key_window() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(ns_window) = NSApplication::sharedApplication(mtm).keyWindow() else { return };
    if !ns_window.styleMask().contains(NSWindowStyleMask::Closable) || !button_enabled(&ns_window, OWNER_BUTTONS[0]) {
        return;
    }
    let sender: Option<&AnyObject> = None;
    // SAFETY: `performSelector:withObject:afterDelay:` is NSObject's, on the main thread (`mtm`); `performClose:`
    // takes a sender object, and nil is a valid one.
    unsafe {
        let _: () = msg_send![&*ns_window, performSelector: sel!(performClose:), withObject: sender, afterDelay: 0.0f64];
    }
}

/// The Edit menu's Undo or Redo (#1521) when the key window is not one of GPUI's but a panel of the system's (a save or
/// open panel): `undo:` or `redo:` down its responder chain, as a menu item with that action sends it, so the panel's
/// text field undoes. GPUI's menu sends both items to ShareX's own text boxes instead. False, doing nothing, when the
/// key window is GPUI's or there is none.
pub(super) fn undo_in_system_key_window(redo: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = app.keyWindow() else { return false };
    let gpui = [c"GPUIWindow", c"GPUIPanel"].iter().filter_map(|name| AnyClass::get(name)).any(|class| window.isKindOfClass(class));
    if gpui {
        return false;
    }
    let action = if redo { sel!(redo:) } else { sel!(undo:) };
    let nobody: Option<&AnyObject> = None;
    // SAFETY: `sendAction:to:from:` is NSApplication's, on the main thread (`mtm`); a nil target sends the action down
    // the key window's responder chain, and a nil sender is valid.
    let _: bool = unsafe { msg_send![&*app, sendAction: action, to: nobody, from: nobody] };
    true
}

/// The level a window at `level` moves to for `topmost`, or `None` when it stays where it is.
fn topmost_level(level: NSWindowLevel, topmost: bool) -> Option<NSWindowLevel> {
    if topmost {
        (level != NSFloatingWindowLevel).then_some(NSFloatingWindowLevel)
    } else {
        (level > NSNormalWindowLevel).then_some(NSNormalWindowLevel)
    }
}

/// `NSMainMenuWindowLevel`: the level of the menu bar.
const MAIN_MENU_LEVEL: NSWindowLevel = 24;

/// The level a window that covers the menu bar needs: above the main menu's. GPUI puts a pop-up at the pop-up menu
/// level (101), which already is, and a window that was lowered (Stay on top turned off, [`topmost_level`]) is put back.
fn covering_level(level: NSWindowLevel) -> NSWindowLevel {
    level.max(MAIN_MENU_LEVEL + 1)
}

/// The style a window that covers its screen has: borderless, keeping only what keeps it from taking the app's focus
/// (`NSWindowStyleMaskNonactivatingPanel`). GPUI gives a window without a title bar the titled style with the title bar
/// hidden, and AppKit keeps the frame of a titled window below the menu bar (`constrainFrameRect:toScreen:`), with
/// rounded top corners, whatever its level (#1505).
fn covering_style(style: NSWindowStyleMask) -> NSWindowStyleMask {
    NSWindowStyleMask::Borderless | (style & NSWindowStyleMask::NonactivatingPanel)
}

/// Makes a window cover the whole screen it is on, the menu bar included (#1505, the Region capture overlay): a
/// borderless style, a level above the menu bar's, and the screen's whole frame, not the part below the menu bar.
/// Runs on the main thread's next turn, not now: the new frame makes AppKit tell GPUI at once that the window moved
/// and resized, and GPUI can't take that inside the update that is calling this (as `Window::resize` does on macOS,
/// it is spawned). False, doing nothing, when the window has no native window or screen.
pub(super) fn cover_screen(window: &gpui::Window, cx: &gpui::App) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = ns_window(window, mtm) else { return false };
    // `NSWindow.screen` is nil for a window that isn't on a screen.
    // SAFETY: `screen` is NSWindow's, answering `NSScreen` or nil, on the main thread (`mtm`).
    let screen: Option<Retained<AnyObject>> = unsafe { msg_send![&*ns_window, screen] };
    let Some(screen) = screen else { return false };
    // SAFETY: `frame` is NSScreen's, answering its `NSRect`.
    let frame: NSRect = unsafe { msg_send![&*screen, frame] };
    cx.foreground_executor()
        .spawn(async move {
            apply_cover(&ns_window, frame);
        })
        .detach();
    true
}

/// Has the system take what `window` draws as sRGB. GPUI's Metal layer has no colour space, so its colours go to the
/// display as they are, which on a Display P3 one is more vivid than the same colours in other apps. False, doing
/// nothing, when the window has no such layer.
pub(super) fn show_in_srgb(window: &gpui::Window) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(view) = super::macos_dialogs::ns_view(window, mtm) else { return false };
    // SAFETY: a constant of Core Graphics.
    let Some(srgb) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) else { return false };
    // SAFETY: `layer` is NSView's, answering its layer or nil, on the main thread; `setColorspace:` is CAMetalLayer's and
    // is sent only to a layer that has it.
    unsafe {
        let layer: Option<Retained<AnyObject>> = msg_send![&*view, layer];
        let Some(layer) = layer else { return false };
        let has_colors: bool = msg_send![&*layer, respondsToSelector: sel!(setColorspace:)];
        if has_colors {
            let _: () = msg_send![&*layer, setColorspace: &*srgb];
        }
        has_colors
    }
}

/// Changing the style mask of a key window takes the key from it and drops its first responder (the content view GPUI
/// types into), so the overlay would get no keys (Escape, the arrow keys). It is made key again with the first
/// responder it had, as GPUI does when it shows a window.
fn apply_cover(ns_window: &NSWindow, frame: NSRect) {
    let was_key = ns_window.isKeyWindow();
    // SAFETY: `firstResponder` is NSWindow's, answering an `NSResponder` or nil, on the main thread.
    let responder: Option<Retained<AnyObject>> = unsafe { msg_send![ns_window, firstResponder] };
    ns_window.setStyleMask(covering_style(ns_window.styleMask()));
    ns_window.setLevel(covering_level(ns_window.level()));
    ns_window.setFrame_display(frame, true);
    if was_key {
        let nobody: Option<&AnyObject> = None;
        // SAFETY: `makeKeyAndOrderFront:` takes a sender, nil is valid; `makeFirstResponder:` takes the `NSResponder`
        // the window had (or nil) and answers whether it accepted it, on the main thread.
        unsafe {
            let _: () = msg_send![ns_window, makeKeyAndOrderFront: nobody];
            if let Some(responder) = responder {
                let _: bool = msg_send![ns_window, makeFirstResponder: &*responder];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{about_center, covering_level, covering_style, dialog_topmost_level, followed_level, max_size_at_least, raised_level, topmost_level, OwnerButtons};
    use objc2_app_kit::{NSFloatingWindowLevel, NSNormalWindowLevel, NSWindowStyleMask};

    /// The input box: 1000 x 120 at most, over GPUI's minimum of 384 x 120 (#1705).
    #[test]
    fn a_maximum_never_goes_under_the_minimum() {
        assert_eq!(max_size_at_least((1000.0, 120.0), (384.0, 120.0)), (1000.0, 120.0));
        assert_eq!(max_size_at_least((200.0, 500.0), (400.0, 300.0)), (400.0, 500.0));
        assert_eq!(max_size_at_least((-5.0, f64::NAN), (0.0, 50.0)), (0.0, 50.0));
        assert_eq!(max_size_at_least((f64::INFINITY, 120.0), (384.0, 120.0)), (f32::MAX as f64, 120.0));
        assert_eq!(max_size_at_least((f64::NAN, 120.0), (f64::INFINITY, 0.0)), (f32::MAX as f64, 120.0));
    }

    #[test]
    fn a_dialog_takes_a_higher_owner_level_only() {
        assert_eq!(raised_level(NSNormalWindowLevel, NSFloatingWindowLevel), Some(NSFloatingWindowLevel));
        assert_eq!(raised_level(NSNormalWindowLevel, NSNormalWindowLevel), None);
        assert_eq!(raised_level(NSFloatingWindowLevel, NSNormalWindowLevel), None);
    }

    /// Stay on top turned on and off under an open dialog: the dialog goes up with its owner and back to its own level,
    /// never below it.
    #[test]
    fn a_dialog_follows_its_owner_level() {
        assert_eq!(followed_level(NSNormalWindowLevel, NSFloatingWindowLevel), NSFloatingWindowLevel);
        assert_eq!(followed_level(NSNormalWindowLevel, NSNormalWindowLevel), NSNormalWindowLevel);
        assert_eq!(followed_level(NSFloatingWindowLevel, NSNormalWindowLevel), NSFloatingWindowLevel);
    }

    /// A dialog already at its kept-on-top owner's level and made topmost itself stays there, and when the owner's Stay
    /// on top goes off it keeps its own floating level instead of dropping to normal; one made not topmost under a
    /// floating owner stays at the owner's level.
    #[test]
    fn a_dialog_at_its_owner_level_keeps_its_own_topmost() {
        let own = topmost_level(NSNormalWindowLevel, true).unwrap_or(NSNormalWindowLevel);
        assert_eq!(dialog_topmost_level(NSFloatingWindowLevel, own, NSFloatingWindowLevel), None);
        assert_eq!(followed_level(own, NSNormalWindowLevel), NSFloatingWindowLevel);
        assert_eq!(dialog_topmost_level(NSFloatingWindowLevel, NSNormalWindowLevel, NSFloatingWindowLevel), None);
        assert_eq!(dialog_topmost_level(NSFloatingWindowLevel, NSNormalWindowLevel, NSNormalWindowLevel), Some(NSNormalWindowLevel));
    }

    #[test]
    fn an_owner_gets_its_buttons_back_after_its_last_dialog() {
        let mut held = OwnerButtons::default();
        assert!(held.add(7, || [true, false]));
        assert!(!held.add(7, || unreachable!()));
        assert!(held.add(9, || [true, true]));
        assert_eq!(held.remove(7), None);
        assert_eq!(held.remove(7), Some([true, false]));
        assert_eq!(held.remove(7), None);
        assert_eq!(held.remove(9), Some([true, true]));
    }

    /// A dialog opened 140 points high, centred at y 400, keeps that centre at 270 points (65 points lower
    /// before), on whole device pixels.
    #[test]
    fn a_resize_about_the_centre_keeps_the_middle() {
        assert_eq!(about_center((100.0, 330.0, 480.0, 140.0), (480.0, 270.0), 2.0), (100.0, 265.0));
        assert_eq!(about_center((0.0, 0.0, 100.0, 100.0), (99.0, 99.0), 2.0), (0.5, 0.5));
        assert_eq!(about_center((0.0, 0.0, 100.0, 100.0), (99.0, 99.0), 1.0), (1.0, 1.0));
    }

    #[test]
    fn topmost_raises_a_normal_window_to_floating_and_back() {
        assert_eq!(topmost_level(0, true), Some(3));
        assert_eq!(topmost_level(3, false), Some(0));
    }

    /// A popup at kCGPopUpMenuWindowLevel (101), where GPUI puts its popups, kept on top comes down to floating, the
    /// level it gets after Stay on top is turned off and on again.
    #[test]
    fn a_popup_kept_on_top_goes_to_the_floating_level() {
        assert_eq!(topmost_level(101, true), Some(3));
        assert_eq!(topmost_level(3, true), None);
        assert_eq!(topmost_level(0, false), None);
    }

    /// The Actions toolbar and a pinned image are popups at the pop-up menu level; without Stay on top they go to the
    /// normal level, so other windows can cover them (#1508).
    #[test]
    fn a_popup_not_kept_on_top_goes_to_the_normal_level() {
        assert_eq!(topmost_level(101, false), Some(0));
    }

    /// The Region capture overlay (#1505) is at the pop-up menu level, above the menu bar's 24; a window that was lowered
    /// to the normal level goes above it.
    #[test]
    fn a_covering_window_is_above_the_menu_bar() {
        assert_eq!(covering_level(101), 101);
        assert_eq!(covering_level(3), 25);
        assert_eq!(covering_level(0), 25);
        assert_eq!(covering_level(24), 25);
    }

    #[test]
    fn a_covering_window_is_borderless_and_keeps_its_panel_behaviour() {
        let popup = NSWindowStyleMask::Titled | NSWindowStyleMask::FullSizeContentView | NSWindowStyleMask::NonactivatingPanel;
        let covering = covering_style(popup);
        assert!(!covering.contains(NSWindowStyleMask::Titled));
        assert!(!covering.contains(NSWindowStyleMask::FullSizeContentView));
        assert!(covering.contains(NSWindowStyleMask::NonactivatingPanel));
        assert_eq!(covering_style(NSWindowStyleMask::Titled | NSWindowStyleMask::Closable), NSWindowStyleMask::Borderless);
    }
}
