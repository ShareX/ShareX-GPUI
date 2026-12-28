//! Scrolling capture's input on X11 sessions: what `InputHelpers` and `WindowInfo.Activate` do on Windows, through
//! the XTEST extension (fake key presses and wheel buttons, delivered as if typed) and the EWMH `_NET_ACTIVE_WINDOW`
//! request to the window manager. There is no `WM_VSCROLL` on X11, so the scroll message method sends nothing.
//!
//! Only on an X11 session: under XWayland the fake input reaches X clients alone, and a Wayland session needs the
//! RemoteDesktop portal instead (not done yet).

use crate::input::Key;
use std::ffi::OsStr;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ClientMessageEvent, ConnectionExt as _, EventMask};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// Whether this is an X11 session, where the fake input reaches the windows ShareX captures.
pub fn available() -> bool {
    let var = std::env::var_os;
    is_x_server(var("DISPLAY").as_deref(), var("WAYLAND_DISPLAY").as_deref(), var("XDG_SESSION_TYPE").as_deref())
}

/// [`available`] for these values of `DISPLAY`, `WAYLAND_DISPLAY` and `XDG_SESSION_TYPE`. The session type catches
/// Xwayland in a Wayland session that was started without `WAYLAND_DISPLAY` (#1447).
fn is_x_server(display: Option<&OsStr>, wayland_display: Option<&OsStr>, session_type: Option<&OsStr>) -> bool {
    wayland_display.is_none()
        && display.is_some_and(|d| !d.is_empty())
        && !session_type.is_some_and(|t| t.eq_ignore_ascii_case("wayland"))
}

fn connect() -> Option<(RustConnection, usize)> {
    if !available() {
        return None;
    }
    match x11rb::connect(None) {
        Ok(c) => Some(c),
        Err(e) => {
            log::debug!("scrolling capture input: no X11 connection: {e}");
            None
        }
    }
}

/// The X keysyms of the keys Scrolling capture presses (`XK_Home`, `XK_Down`, `XK_Page_Down`).
fn keysym(key: Key) -> u32 {
    match key {
        Key::Home => 0xff50,
        Key::Down => 0xff54,
        Key::PageDown => 0xff56,
    }
}

/// The keycode that gives `sym` without a modifier.
fn keycode(conn: &RustConnection, sym: u32) -> Option<u8> {
    let setup = conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let map = conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
    let per = map.keysyms_per_keycode.max(1) as usize;
    unmodified_key(&map.keysyms, per, sym).map(|i| min + i as u8)
}

/// Which key of the mapping, `per` keysyms a key, gives `sym` when pressed alone. Layouts like Neo have the arrows and
/// Home on a letter key's other layer too, and that key comes first: pressed alone it would type the letter.
fn unmodified_key(keysyms: &[u32], per: usize, sym: u32) -> Option<usize> {
    keysyms.chunks(per).position(|syms| syms.first() == Some(&sym))
}

/// Sends fake events (`XTestFakeInput`): each is an event type and its detail (keycode or button), pressed at the
/// current time on the pointer's screen.
fn fake(conn: &RustConnection, events: &[(u8, u8)]) -> bool {
    for &(kind, detail) in events {
        if conn.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0).is_err() {
            return false;
        }
    }
    conn.flush().is_ok()
}

pub fn send_key_press(key: Key) -> bool {
    let Some((conn, _)) = connect() else { return false };
    let Some(code) = keycode(&conn, keysym(key)) else {
        log::debug!("scrolling capture input: no keycode for {key:?}");
        return false;
    };
    fake(&conn, &[(xproto::KEY_PRESS_EVENT, code), (xproto::KEY_RELEASE_EVENT, code)])
}

/// The wheel under the pointer, one click of button 4 (up) or 5 (down) for each notch of 120.
pub fn send_mouse_wheel(delta: i32) -> bool {
    let Some((conn, _)) = connect() else { return false };
    let button = if delta < 0 { 5 } else { 4 };
    let notches = (delta.unsigned_abs() / 120).max(1);
    let events: Vec<(u8, u8)> =
        (0..notches).flat_map(|_| [(xproto::BUTTON_PRESS_EVENT, button), (xproto::BUTTON_RELEASE_EVENT, button)]).collect();
    fake(&conn, &events)
}

/// Asks the window manager to activate the window (`_NET_ACTIVE_WINDOW`, source 2 as a pager or a tool asks),
/// and raises it for window managers without EWMH.
pub fn activate_window(handle: u64) -> bool {
    let Ok(window) = u32::try_from(handle) else { return false };
    if window == 0 {
        return false;
    }
    let Some((conn, screen)) = connect() else { return false };
    let root = conn.setup().roots[screen].root;
    let sent = (|| -> Option<()> {
        let atom = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
        let event = ClientMessageEvent::new(32, window, atom, [2, x11rb::CURRENT_TIME, 0, 0, 0]);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event).ok()?;
        let raise = xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE);
        conn.configure_window(window, &raise).ok()?;
        conn.flush().ok()
    })();
    sent.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xwayland_in_a_wayland_session_is_not_an_x_server() {
        let v = |s: &'static str| Some(OsStr::new(s));
        assert!(is_x_server(v(":0"), None, v("x11")));
        assert!(is_x_server(v(":0"), None, None));
        assert!(is_x_server(v(":0"), None, v("tty")));
        assert!(!is_x_server(v(":0"), None, v("wayland")));
        assert!(!is_x_server(v(":0"), v("wayland-0"), v("x11")));
        assert!(!is_x_server(v(""), None, None));
    }

    #[test]
    fn a_letter_key_with_the_arrow_on_another_layer_is_not_pressed() {
        let down = keysym(Key::Down);
        let (letter, plain) = ([0x65, 0x45, down], [down, 0, down]);
        assert_eq!(unmodified_key(&[letter, plain].concat(), 3, down), Some(1));
        assert_eq!(unmodified_key(&letter, 3, down), None);
    }
}
