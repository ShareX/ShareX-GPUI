//! Whether Shift is down, and the numeric keypad's operator keys, on macOS (#819). GPUI names them after the character
//! they type ("+", "-", "*", "/"), as it names the main keyboard's keys, and its key event carries no key code. It
//! dispatches the event while AppKit handles the key, so `[NSApp currentEvent]` is still that key event, and its
//! virtual key code tells the keypad from the main keyboard (`kVK_ANSI_KeypadPlus` 69, `kVK_ANSI_KeypadMinus` 78,
//! `kVK_ANSI_KeypadMultiply` 67, `kVK_ANSI_KeypadDivide` 75, from `HIToolbox/Events.h`).

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};

/// Whether Shift is down now, also while another app has the keyboard.
pub(crate) fn shift_down() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Shift)
}

/// The keypad key behind a key event GPUI named `key`, while that event is being dispatched: its name as GPUI gives it
/// on X11 and Wayland ([`super::keypad_operator`]), or `None` when it came from the main keyboard.
pub(crate) fn keypad_operator(key: &str) -> Option<&'static str> {
    let (code, name) = match key {
        "+" => (69u16, "add"),
        "-" => (78, "subtract"),
        "*" => (67, "multiply"),
        "/" => (75, "divide"),
        _ => return None,
    };
    let mtm = MainThreadMarker::new()?;
    let event = NSApplication::sharedApplication(mtm).currentEvent()?;
    (event.r#type() == NSEventType::KeyDown && event.keyCode() == code).then_some(name)
}
