//! Hotkeys on the keys `hotkeys::code` has no name for, by their virtual key code, as `WindowsHotkeyHost` registers every
//! key: those that open the calculator or the mail, a browser's, the menu key, the backtick key of a British keyboard
//! (`Oem8`), the slash key of a Brazilian one, and the like. Their presses go to the same channel as those of the other
//! hotkeys.

use crate::hotkeys::HotkeyFailureReason;
use global_hotkey::hotkey::Modifiers;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, SetWindowLongPtrW, GWLP_WNDPROC, HWND_MESSAGE, WM_HOTKEY};

static EVENTS: OnceLock<async_channel::Sender<GlobalHotKeyEvent>> = OnceLock::new();

/// These hotkeys, registered on a window of their own on the thread they are made on.
pub struct RawHotkeys {
    /// Made for the first of them: most people have none.
    window: HWND,
    ids: Vec<u32>,
}

impl RawHotkeys {
    /// Sends the presses to `events`; the first channel stays for the run, as `global-hotkey` keeps its first handler.
    pub fn new(events: async_channel::Sender<GlobalHotKeyEvent>) -> Self {
        let _ = EVENTS.set(events);
        Self { window: std::ptr::null_mut(), ids: Vec::new() }
    }

    /// The id the presses of `key` with `modifiers` have; `None` for what isn't a key of a keyboard.
    pub fn id(key: i32, modifiers: Modifiers) -> Option<u32> {
        // Ctrl+Break, and what else is a key: before those are the mouse's buttons.
        if key != 0x03 && !(0x08..0xFF).contains(&key) {
            return None;
        }
        // Apart from the ids of `global-hotkey`, which are its modifiers and key and never have this bit.
        Some(0x4000_0000 | flags(modifiers) << 8 | key as u32)
    }

    /// Registers `key` with `modifiers` and gives the id its presses have.
    pub fn register(&mut self, key: i32, modifiers: Modifiers) -> Result<u32, HotkeyFailureReason> {
        let id = Self::id(key, modifiers).ok_or(HotkeyFailureReason::UnsupportedKey)?;
        if self.ids.contains(&id) {
            return Err(HotkeyFailureReason::AlreadyInUse);
        }
        self.make_window()?;
        // SAFETY: the window is this thread's own.
        if unsafe { RegisterHotKey(self.window, id as i32, flags(modifiers) | MOD_NOREPEAT, key as u32) } == 0 {
            // SAFETY: no call has come between.
            let code = unsafe { GetLastError() };
            let taken = code == ERROR_HOTKEY_ALREADY_REGISTERED;
            return Err(if taken { HotkeyFailureReason::AlreadyInUse } else { HotkeyFailureReason::SystemError(std::io::Error::from_raw_os_error(code as i32).to_string()) });
        }
        self.ids.push(id);
        Ok(id)
    }

    pub fn unregister_all(&mut self) {
        for id in self.ids.drain(..) {
            // SAFETY: the window is this thread's own.
            unsafe { UnregisterHotKey(self.window, id as i32) };
        }
    }

    fn make_window(&mut self) -> Result<(), HotkeyFailureReason> {
        if !self.window.is_null() {
            return Ok(());
        }
        let class: Vec<u16> = "Static\0".encode_utf16().collect();
        // SAFETY: a window for messages only, of a class of the system's, which then takes them itself.
        unsafe {
            self.window = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            if self.window.is_null() {
                return Err(HotkeyFailureReason::SystemError(std::io::Error::last_os_error().to_string()));
            }
            SetWindowLongPtrW(self.window, GWLP_WNDPROC, on_message as *const () as isize);
        }
        Ok(())
    }
}

/// The `MOD_` flags of `RegisterHotKey`.
fn flags(modifiers: Modifiers) -> u32 {
    [(Modifiers::ALT, MOD_ALT), (Modifiers::CONTROL, MOD_CONTROL), (Modifiers::SHIFT, MOD_SHIFT), (Modifiers::META, MOD_WIN)]
        .into_iter()
        .filter(|(modifier, _)| modifiers.contains(*modifier))
        .fold(0, |flags, (_, flag)| flags | flag)
}

impl Drop for RawHotkeys {
    fn drop(&mut self) {
        self.unregister_all();
        if !self.window.is_null() {
            // SAFETY: the window is this thread's own.
            unsafe { DestroyWindow(self.window) };
        }
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_HOTKEY
        && let Some(events) = EVENTS.get()
    {
        let _ = events.try_send(GlobalHotKeyEvent { id: wparam as u32, state: HotKeyState::Pressed });
        return 0;
    }
    // SAFETY: the message as it came.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

    #[test]
    fn a_key_without_a_name_registers_and_is_heard() {
        const OEM_8: i32 = 223;
        let (sender, receiver) = async_channel::unbounded();
        let mut hotkeys = RawHotkeys::new(sender);
        let all = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::META;
        let id = hotkeys.register(OEM_8, all).expect("nobody else has these keys");
        assert_eq!(hotkeys.register(OEM_8, all), Err(HotkeyFailureReason::AlreadyInUse));
        assert_eq!(hotkeys.register(0, all), Err(HotkeyFailureReason::UnsupportedKey));
        // SAFETY: the window made above.
        unsafe { SendMessageW(hotkeys.window, WM_HOTKEY, id as usize, 0) };
        let event = receiver.try_recv().unwrap();
        assert_eq!((event.id, event.state), (id, HotKeyState::Pressed));
        // Given back, it can be taken again.
        hotkeys.unregister_all();
        assert_eq!(hotkeys.register(OEM_8, all), Ok(id));
    }
}
