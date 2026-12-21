//! `InputHelpers` and `WindowInfo.Activate` on Windows.

use crate::input::{Key, ScrollCommand};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, VIRTUAL_KEY, VK_DOWN, VK_HOME, VK_NEXT, VK_NUMPAD0,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, SendMessageW, SetForegroundWindow, GA_ROOT, SB_LINEDOWN, SB_TOP, WM_VSCROLL};

/// Whether `VK_NUMPAD0 + digit` is down for the message being handled (`GetKeyState`).
pub fn number_pad_digit_down(digit: u8) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    (unsafe { GetKeyState((VK_NUMPAD0 + digit as u16) as i32) } as u16 & 0x8000) != 0
}

fn send(inputs: &[INPUT]) -> bool {
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    // Home, Down and Page Down are on the extended keypad (`InputManager.IsExtendedKey`).
    let flags = KEYEVENTF_EXTENDEDKEY | if up { KEYEVENTF_KEYUP } else { 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Whether `handle` is its own root window (`GetAncestor(GA_ROOT)`), not a child control.
pub fn is_top_level(handle: u64) -> bool {
    let hwnd = handle as HWND;
    !hwnd.is_null() && unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd
}

/// `SetForegroundWindow` on the selected window's top-level window: a detected control cannot be brought to the
/// front itself.
pub fn activate_window(handle: u64) -> bool {
    let hwnd = handle as HWND;
    if hwnd.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };
    unsafe { SetForegroundWindow(target) != 0 }
}

pub fn send_key_press(key: Key) -> bool {
    let vk = match key {
        Key::Home => VK_HOME,
        Key::Down => VK_DOWN,
        Key::PageDown => VK_NEXT,
    };
    send(&[key_input(vk, false), key_input(vk, true)])
}

pub fn send_mouse_wheel(delta: i32) -> bool {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, time: 0, dwExtraInfo: 0 } },
    };
    send(&[input])
}

pub fn send_scroll_message(handle: u64, command: ScrollCommand) -> bool {
    let hwnd = handle as HWND;
    if hwnd.is_null() {
        return false;
    }
    let command = match command {
        ScrollCommand::Top => SB_TOP,
        ScrollCommand::LineDown => SB_LINEDOWN,
    };
    unsafe { SendMessageW(hwnd, WM_VSCROLL, command as usize, 0) };
    true
}
