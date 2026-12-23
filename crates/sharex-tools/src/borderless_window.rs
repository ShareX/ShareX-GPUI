//! Borderless window (`ShareX.Tools/Tools/BorderlessWindow/BorderlessWindowManager`): takes the caption and frame
//! off another application's window and sizes it to its monitor, and puts both back on the second toggle. The window
//! calls go through [`Backend`]; [`crate::sys`] has the real one, on Windows only as in ShareX.

use crate::inspect_window::{Handle, Rect};
use std::collections::HashMap;
use std::sync::Mutex;

/// `WS_CAPTION | WS_MAXIMIZEBOX | WS_SYSMENU | WS_THICKFRAME`, taken off the style.
pub const REMOVED_STYLE: u32 = 0x00C0_0000 | 0x0001_0000 | 0x0008_0000 | 0x0004_0000;
/// `WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE`, taken off the extended style.
pub const REMOVED_EX_STYLE: u32 = 0x0000_0200 | 0x0000_0001 | 0x0002_0000;

/// The window calls the toggle needs (`WindowInfo`, `NativeMethods`, `CaptureHelpers.GetScreenBounds`).
pub trait Backend {
    fn is_minimized(&self, h: Handle) -> bool;
    fn restore(&self, h: Handle);
    fn styles(&self, h: Handle) -> (u32, u32);
    fn set_styles(&self, h: Handle, style: u32, ex_style: u32);
    fn window_rect(&self, h: Handle) -> Rect;
    /// The bounds or the working area of the monitor the window is on.
    fn monitor_rect(&self, h: Handle, working_area: bool) -> Rect;
    /// `SetWindowPos` with `SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_NOZORDER`, and `SWP_NOMOVE | SWP_NOSIZE` when
    /// `rect` is `None`.
    fn set_window_pos(&self, h: Handle, rect: Option<Rect>) -> anyhow::Result<()>;
    /// `NativeMethods.SearchWindow`: the window with exactly this title, else one whose title contains it (any case).
    fn search_window(&self, title: &str) -> Handle;
}

/// `BorderlessWindowInfo`: what the window had before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Saved {
    rect: Rect,
    style: u32,
    ex_style: u32,
}

/// `BorderlessWindows`: the windows made borderless, by handle.
#[derive(Default)]
pub struct Manager {
    saved: Mutex<HashMap<Handle, Saved>>,
}

impl Manager {
    #[cfg(test)]
    pub fn is_borderless(&self, h: Handle) -> bool {
        self.saved.lock().is_ok_and(|s| s.contains_key(&h))
    }

    /// `ToggleBorderlessWindow(string)`: the window found by its title, `false` when none is.
    pub fn toggle_title(&self, b: &dyn Backend, title: &str, use_working_area: bool) -> anyhow::Result<bool> {
        if title.trim().is_empty() {
            return Ok(false);
        }
        let h = b.search_window(title);
        if h == 0 {
            return Ok(false);
        }
        self.toggle(b, h, use_working_area)?;
        Ok(true)
    }

    /// `ToggleBorderlessWindow(IntPtr)`.
    pub fn toggle(&self, b: &dyn Backend, h: Handle, use_working_area: bool) -> anyhow::Result<()> {
        let saved = self.saved.lock().ok().and_then(|s| s.get(&h).copied());
        if b.is_minimized(h) {
            b.restore(h);
        }
        match saved {
            // `RestoreWindow`.
            Some(info) => {
                if let Ok(mut s) = self.saved.lock() {
                    s.remove(&h);
                }
                b.set_styles(h, info.style, info.ex_style);
                b.set_window_pos(h, Some(info.rect))?;
            }
            // `MakeWindowBorderless`.
            None => {
                let (style, ex_style) = b.styles(h);
                let info = Saved { rect: b.window_rect(h), style, ex_style };
                // Kept before anything changes: the frame can be put back even when the window can't be resized.
                if let Ok(mut s) = self.saved.lock() {
                    s.insert(h, info);
                }
                b.set_styles(h, style & !REMOVED_STYLE, ex_style & !REMOVED_EX_STYLE);
                let bounds = b.monitor_rect(h, use_working_area);
                b.set_window_pos(h, (!bounds.is_empty()).then_some(bounds))?;
            }
        }
        Ok(())
    }
}

/// The one manager of the app, as ShareX's static class.
pub fn manager() -> &'static Manager {
    static MANAGER: std::sync::OnceLock<Manager> = std::sync::OnceLock::new();
    MANAGER.get_or_init(Manager::default)
}

/// The platform's window calls; `None` where ShareX has none (macOS, Linux).
pub fn backend() -> Option<&'static dyn Backend> {
    crate::sys::borderless_window::backend()
}

/// Whether this platform can make a window borderless at all: where it can't, the tool and its jobs aren't offered
/// (D164, #1532).
pub fn available() -> bool {
    backend().is_some()
}

/// `MakeActiveWindowBorderless`: the foreground window, when there is one.
pub fn foreground_window() -> Handle {
    crate::sys::borderless_window::foreground_window()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        minimized: RefCell<bool>,
        styles: RefCell<(u32, u32)>,
        rect: RefCell<Rect>,
        found: Handle,
        stuck: bool,
    }

    impl Backend for Fake {
        fn is_minimized(&self, _: Handle) -> bool {
            *self.minimized.borrow()
        }
        fn restore(&self, _: Handle) {
            *self.minimized.borrow_mut() = false;
        }
        fn styles(&self, _: Handle) -> (u32, u32) {
            *self.styles.borrow()
        }
        fn set_styles(&self, _: Handle, style: u32, ex_style: u32) {
            *self.styles.borrow_mut() = (style, ex_style);
        }
        fn window_rect(&self, _: Handle) -> Rect {
            *self.rect.borrow()
        }
        fn monitor_rect(&self, _: Handle, working_area: bool) -> Rect {
            Rect { x: 0, y: 0, width: 1920, height: if working_area { 1040 } else { 1080 } }
        }
        fn set_window_pos(&self, _: Handle, rect: Option<Rect>) -> anyhow::Result<()> {
            anyhow::ensure!(!self.stuck, "the window can't be moved");
            if let Some(r) = rect {
                *self.rect.borrow_mut() = r;
            }
            Ok(())
        }
        fn search_window(&self, _: &str) -> Handle {
            self.found
        }
    }

    #[test]
    fn toggling_twice_puts_the_frame_and_size_back() {
        let style = 0x14CF_0000; // WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPSIBLINGS
        let fake = Fake { minimized: RefCell::new(true), styles: RefCell::new((style, 0x0000_0300)), rect: RefCell::new(Rect { x: 10, y: 20, width: 800, height: 600 }), found: 42, stuck: false };
        let m = Manager::default();
        assert!(m.toggle_title(&fake, "Notepad", true).unwrap());
        assert!(m.is_borderless(42));
        assert!(!*fake.minimized.borrow());
        let (s, ex) = *fake.styles.borrow();
        assert_eq!(s & REMOVED_STYLE, 0);
        assert_eq!(ex & REMOVED_EX_STYLE, 0);
        assert_eq!(*fake.rect.borrow(), Rect { x: 0, y: 0, width: 1920, height: 1040 });
        m.toggle(&fake, 42, false).unwrap();
        assert!(!m.is_borderless(42));
        assert_eq!(*fake.styles.borrow(), (style, 0x0000_0300));
        assert_eq!(*fake.rect.borrow(), Rect { x: 10, y: 20, width: 800, height: 600 });
    }

    #[test]
    fn a_window_that_cant_be_resized_still_gets_its_frame_back() {
        let style = 0x14CF_0000;
        let fake = Fake { styles: RefCell::new((style, 0)), stuck: true, ..Default::default() };
        let m = Manager::default();
        assert!(m.toggle(&fake, 7, false).is_err());
        assert!(m.is_borderless(7));
        assert!(m.toggle(&fake, 7, false).is_err());
        assert_eq!(fake.styles.borrow().0, style);
        assert!(!m.is_borderless(7));
    }

    #[test]
    fn a_missing_window_or_empty_title_does_nothing() {
        let fake = Fake::default();
        let m = Manager::default();
        assert!(!m.toggle_title(&fake, "   ", false).unwrap());
        assert!(!m.toggle_title(&fake, "Nothing", false).unwrap());
    }
}
