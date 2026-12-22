//! The pointer's position on X11 sessions (`QueryPointer` on the root window): what `GetCursorPos` answers on Windows,
//! for the tools that open on the pointer's monitor (#1437). Root coordinates are the desktop pixels xcap's monitor
//! bounds use on X11, so no scale is applied.
//!
//! Only on an X11 session: under XWayland the X server knows the pointer only while it is over an X window, and a
//! Wayland session has no global pointer at all, so the callers fall back there.

use std::sync::OnceLock;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

/// One connection for the process, opened on the first ask: a drag reads the pointer on every move.
static CONNECTION: OnceLock<Option<(RustConnection, Window)>> = OnceLock::new();

fn connection() -> Option<&'static (RustConnection, Window)> {
    CONNECTION
        .get_or_init(|| {
            if !super::input::available() {
                return None;
            }
            match x11rb::connect(None) {
                Ok((conn, screen)) => {
                    let root = x11rb::connection::Connection::setup(&conn).roots.get(screen)?.root;
                    Some((conn, root))
                }
                Err(e) => {
                    log::debug!("pointer position: no X11 connection: {e}");
                    None
                }
            }
        })
        .as_ref()
}

/// The pointer in desktop pixels, as the X server has it now; `None` while it is on another X screen, whose root the
/// position would be relative to.
pub fn cursor_position() -> Option<(i32, i32)> {
    pointer_state().map(|(position, _)| position)
}

/// [`cursor_position`] with the mouse buttons that are down: 1 the left, 2 the right, 4 the middle one.
pub fn pointer_state() -> Option<((i32, i32), u8)> {
    use x11rb::protocol::xproto::KeyButMask;
    let (conn, root) = connection()?;
    let reply = conn.query_pointer(*root).ok()?.reply().ok()?;
    let down = |button: KeyButMask| u8::from(reply.mask.contains(button));
    let held = down(KeyButMask::BUTTON1) | down(KeyButMask::BUTTON3) << 1 | down(KeyButMask::BUTTON2) << 2;
    reply.same_screen.then_some(((i32::from(reply.root_x), i32::from(reply.root_y)), held))
}
