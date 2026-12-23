//! Whether Shift is down, and the numeric keypad's operator keys, on Windows. GPUI names `VK_ADD`, `VK_SUBTRACT`,
//! `VK_MULTIPLY` and `VK_DIVIDE` after the character they type ("+", "-", "*", "/"), as it names the main keyboard's
//! keys, and its key event carries no virtual-key code. It dispatches the event while it handles the `WM_KEYDOWN` it
//! came from, so the thread's key state (`GetKeyState`, which follows the key messages the thread has read) still tells
//! which key it was.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_ADD, VK_DIVIDE, VK_MULTIPLY, VK_SHIFT, VK_SUBTRACT};

/// Whether Shift is down now, also while another app has the keyboard.
pub(crate) fn shift_down() -> bool {
    // SAFETY: `GetAsyncKeyState` only reads the keyboard's state.
    unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) < 0 }
}

/// The keypad key behind a key event GPUI named `key`, while that event is being dispatched: its name as GPUI gives it
/// on X11 and Wayland ([`super::keypad_operator`]), or `None` when it came from the main keyboard.
pub(crate) fn keypad_operator(key: &str) -> Option<&'static str> {
    let (vk, name) = match key {
        "+" => (VK_ADD, "add"),
        "-" => (VK_SUBTRACT, "subtract"),
        "*" => (VK_MULTIPLY, "multiply"),
        "/" => (VK_DIVIDE, "divide"),
        _ => return None,
    };
    // SAFETY: `GetKeyState` only reads the calling thread's key state.
    let down = unsafe { GetKeyState(i32::from(vk)) } < 0;
    down.then_some(name)
}
