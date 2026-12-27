//! Inspect window on Linux, X11 sessions (TL-06), past what the C# app does there (its `InspectWindowService` reads
//! windows through user32 only, which isn't there on Linux). The windows are the window manager's managed top-level
//! windows, the EWMH client list, read with the X protocol: title (`_NET_WM_NAME`, else `WM_NAME`), `WM_CLASS`,
//! `_NET_WM_PID` and its process from `/proc`, the icon (`_NET_WM_ICON`), the frame (`_NET_FRAME_EXTENTS`) and client
//! rectangles in root window pixels, and the `_NET_WM_WINDOW_TYPE` and `_NET_WM_STATE` atoms in place of Win32 styles.
//! Always on top is the EWMH `_NET_WM_STATE_ABOVE` request and Opacity the `_NET_WM_WINDOW_OPACITY` property, which
//! a compositing manager applies.
//!
//! X11 toolkits draw their controls inside one window, so there is nothing for Pick control to pick
//! ([`CAN_PICK_CONTROLS`]). A Wayland session has no list of other applications' windows to read: the app asks
//! sharex-session's plan whether to use this backend at all, so it isn't used under XWayland, whose X server lists
//! only the X clients. Here a Wayland display only makes every call find nothing.

use crate::inspect_window::{Handle, ListedWindow, Rect, StyleRows, WindowDetails};
use crate::ruler::Point;
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, GetGeometryReply, MapState, PropMode, TranslateCoordinatesReply, Window};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// Whether Pick control can pick something other than the window: no, toolkits draw their controls themselves.
pub const CAN_PICK_CONTROLS: bool = false;
/// Whether Always on top and Opacity can change another application's window.
pub const CAN_CHANGE_WINDOWS: bool = true;
/// The rows in place of Win32's styles: the window type and state atoms.
pub const STYLE_ROWS: StyleRows = StyleRows::X11;

/// Whether GPUI opens its windows on Wayland: its Linux backend picks Wayland when `WAYLAND_DISPLAY` is set and not
/// empty, else X11 (the rule Region Capture uses).
fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
}

/// A connection to the X server and the atoms this module reads.
struct X {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST,
        _NET_CLIENT_LIST_STACKING,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_ICON,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_OPACITY,
        _NET_FRAME_EXTENTS,
        WM_CLIENT_MACHINE,
    }
}

impl X {
    fn connect() -> Option<X> {
        if wayland_session() {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atoms = Atoms::new(&conn).ok()?.reply().ok()?;
        Some(X { conn, root, atoms })
    }

    /// A property's raw bytes and type (format 8), or its 32-bit values (format 32); `None` when it is not set.
    fn property(&self, window: Window, property: impl Into<Atom>, max_bytes: u32) -> Option<x11rb::protocol::xproto::GetPropertyReply> {
        let reply = self.conn.get_property(false, window, property, AtomEnum::ANY, 0, max_bytes.div_ceil(4)).ok()?.reply().ok()?;
        (reply.type_ != u32::from(AtomEnum::NONE)).then_some(reply)
    }

    fn property32(&self, window: Window, property: impl Into<Atom>, max_values: u32) -> Vec<u32> {
        self.property(window, property, max_values.saturating_mul(4)).and_then(|r| r.value32().map(|v| v.collect())).unwrap_or_default()
    }

    /// The managed top-level windows, front first (`_NET_CLIENT_LIST_STACKING` is bottom first). A window manager
    /// without a stacking list gives `_NET_CLIENT_LIST`, in the order the windows were mapped, so there the newest
    /// window counts as the front one; every EWMH window manager ShareX is tested on has the stacking list.
    fn clients(&self) -> Vec<Window> {
        let mut list = self.property32(self.root, self.atoms._NET_CLIENT_LIST_STACKING, 4096);
        if list.is_empty() {
            list = self.property32(self.root, self.atoms._NET_CLIENT_LIST, 4096);
        }
        list.reverse();
        list
    }

    /// `_NET_WM_NAME` (UTF-8), else `WM_NAME`.
    fn title(&self, window: Window) -> String {
        let read = |property: Atom| self.property(window, property, 4096).map(|r| decode_text(&r.value, r.type_ == u32::from(AtomEnum::STRING)));
        read(self.atoms._NET_WM_NAME).filter(|t| !t.is_empty()).or_else(|| read(AtomEnum::WM_NAME.into())).unwrap_or_default()
    }

    fn wm_class(&self, window: Window) -> (String, String) {
        self.property(window, AtomEnum::WM_CLASS, 1024).map(|r| split_wm_class(&r.value)).unwrap_or_default()
    }

    fn pid(&self, window: Window) -> Option<u32> {
        self.property32(window, self.atoms._NET_WM_PID, 1).first().copied().filter(|&p| p != 0)
    }

    /// Whether the window's client runs on this machine (`WM_CLIENT_MACHINE`, when it says), so its process id is one
    /// of ours to look up.
    fn is_local(&self, window: Window) -> bool {
        let Some(machine) = self.property(window, self.atoms.WM_CLIENT_MACHINE, 256) else { return true };
        let machine = decode_text(&machine.value, true);
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        machine.is_empty() || machine.eq_ignore_ascii_case(host.trim())
    }

    /// The atoms of an atom-list property, by name, asked for together (one round trip).
    fn atom_names(&self, window: Window, property: Atom) -> Vec<String> {
        let cookies: Vec<_> = self.property32(window, property, 64).into_iter().filter_map(|atom| self.conn.get_atom_name(atom).ok()).collect();
        cookies.into_iter().filter_map(|c| Some(String::from_utf8_lossy(&c.reply().ok()?.name).into_owned())).collect()
    }

    /// The client area in root window pixels.
    fn client_rect(&self, window: Window) -> Option<Rect> {
        let g = self.conn.get_geometry(window).ok()?.reply().ok()?;
        let t = self.conn.translate_coordinates(window, self.root, 0, 0).ok()?.reply().ok()?;
        Some(client_area(&g, &t))
    }

    /// The window with the frame its window manager draws around it (`_NET_FRAME_EXTENTS`).
    fn frame_rect(&self, window: Window, client: Rect) -> Rect {
        frame_rect(client, &self.property32(window, self.atoms._NET_FRAME_EXTENTS, 4))
    }

    /// The frames of the shown windows among `windows`, in their order: every request is sent before any reply is
    /// read, so the whole list takes about one round trip (this runs on the UI thread when Pick window clicks).
    fn shown_frames(&self, windows: &[Window]) -> Vec<(Window, Rect)> {
        let c = &self.conn;
        let cookies: Vec<_> = windows
            .iter()
            .map(|&w| {
                (
                    w,
                    c.get_window_attributes(w).ok(),
                    c.get_geometry(w).ok(),
                    c.translate_coordinates(w, self.root, 0, 0).ok(),
                    c.get_property(false, w, self.atoms._NET_FRAME_EXTENTS, AtomEnum::CARDINAL, 0, 4).ok(),
                )
            })
            .collect();
        cookies
            .into_iter()
            .filter_map(|(w, attributes, geometry, origin, extents)| {
                let viewable = attributes?.reply().ok()?.map_state == MapState::VIEWABLE;
                let (g, t) = (geometry?.reply().ok()?, origin?.reply().ok()?);
                let extents: Vec<u32> = extents.and_then(|e| e.reply().ok()).and_then(|r| r.value32().map(|v| v.collect())).unwrap_or_default();
                let client = client_area(&g, &t);
                viewable.then(|| (w, frame_rect(client, &extents)))
            })
            .collect()
    }

    fn icon(&self, window: Window) -> Option<RgbaImage> {
        // 4 MB: every size up to 512x512 (an application that sets 16 to 256 sends about 350 KB).
        let values = self.property32(window, self.atoms._NET_WM_ICON, 1 << 20);
        best_icon(&values)
    }
}

/// A window id as the Inspect window's handle, and back.
fn handle_of(window: Window) -> Handle {
    window as Handle
}

fn window_of(handle: Handle) -> Option<Window> {
    Window::try_from(handle).ok().filter(|&w| w != 0)
}

/// The windows with a title, sorted by title ignoring case, without `ignored` (the Inspect window), the desktop and
/// panels (`_NET_WM_WINDOW_TYPE_DESKTOP` and `_DOCK`, as ShareX leaves out `Progman` and the Start button).
pub fn visible_windows(ignored: Handle) -> Vec<ListedWindow> {
    let Some(x) = X::connect() else { return Vec::new() };
    let mut out = Vec::new();
    for window in x.clients() {
        if handle_of(window) == ignored {
            continue;
        }
        let title = x.title(window);
        if title.trim().is_empty() {
            continue;
        }
        let types = x.property32(window, x.atoms._NET_WM_WINDOW_TYPE, 16);
        if types.iter().any(|&t| t == x.atoms._NET_WM_WINDOW_TYPE_DESKTOP || t == x.atoms._NET_WM_WINDOW_TYPE_DOCK) {
            continue;
        }
        if x.client_rect(window).is_none_or(|r| r.width <= 0 || r.height <= 0) {
            continue;
        }
        let process_name = x.pid(window).filter(|_| x.is_local(window)).map(|pid| process(pid).0).unwrap_or_default();
        out.push(ListedWindow { handle: handle_of(window), title, process_name, icon: x.icon(window) });
    }
    out.sort_by_key(|w| w.title.to_lowercase());
    out
}

/// The frontmost shown window whose frame holds a root window pixel; none where that is `ignored` (the Inspect window,
/// which a window manager that won't minimize windows, i3, leaves on screen while picking). The pickers are
/// override-redirect windows, which the window manager doesn't list.
pub fn window_at_point(px: i32, py: i32, _top_level: bool, ignored: Handle) -> Handle {
    let Some(x) = X::connect() else { return 0 };
    let found = x.shown_frames(&x.clients()).into_iter().find(|(_, frame)| frame.contains(Point::new(px, py))).map_or(0, |(w, _)| handle_of(w));
    if found == ignored { 0 } else { found }
}

/// What X11 has of a window: title, `WM_CLASS`, its process, its frame and client rectangles, and its type and state
/// atoms.
pub fn details(handle: Handle) -> WindowDetails {
    let empty = WindowDetails { handle, opacity: 255, ..Default::default() };
    let (Some(window), Some(x)) = (window_of(handle), X::connect()) else { return empty };
    let Some(client) = x.client_rect(window) else { return empty };
    let (instance_name, class_name) = x.wm_class(window);
    let process_id = x.pid(window);
    let (process_name, process_file_name) = process_id.filter(|_| x.is_local(window)).map(process).unwrap_or_default();
    let window_states = x.atom_names(window, x.atoms._NET_WM_STATE);
    let opacity = x.property32(window, x.atoms._NET_WM_WINDOW_OPACITY, 1).first().map_or(255, |&o| opacity_alpha(o));
    WindowDetails {
        handle,
        title: x.title(window),
        class_name,
        instance_name,
        process_name,
        process_file_name,
        process_id,
        rectangle: x.frame_rect(window, client),
        client_rectangle: client,
        top_most: window_states.iter().any(|s| s == "_NET_WM_STATE_ABOVE"),
        window_types: x.atom_names(window, x.atoms._NET_WM_WINDOW_TYPE),
        window_states,
        opacity,
        ..Default::default()
    }
}

pub fn icon(handle: Handle) -> Option<RgbaImage> {
    let window = window_of(handle)?;
    X::connect()?.icon(window)
}

/// Asks the window manager to keep the window above the others, or not (EWMH `_NET_WM_STATE` request).
pub fn set_top_most(handle: Handle, top_most: bool) -> anyhow::Result<()> {
    let x = X::connect().ok_or_else(|| anyhow::anyhow!("no X11 display"))?;
    let window = window_of(handle).ok_or_else(|| anyhow::anyhow!("no window"))?;
    // The request goes to the root window and names the window only in its data, so a window that closed would go
    // unnoticed: ask for it first (BadWindow).
    x.conn.get_window_attributes(window)?.reply()?;
    // _NET_WM_STATE_REMOVE 0, _NET_WM_STATE_ADD 1; source indication 2, a pager or tool acting for the user.
    let event = ClientMessageEvent::new(32, window, x.atoms._NET_WM_STATE, [u32::from(top_most), x.atoms._NET_WM_STATE_ABOVE, 0, 2, 0]);
    x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event)?.check()?;
    // The window manager changes the state after this returns; Refresh, right after, reads it, so wait for it
    // (a few milliseconds), at most 50 ms where the window manager ignores the request.
    for _ in 0..5 {
        let above = x.conn.get_property(false, window, x.atoms._NET_WM_STATE, AtomEnum::ATOM, 0, 64)?.reply()?;
        if above.value32().is_some_and(|mut v| v.any(|a| a == x.atoms._NET_WM_STATE_ABOVE)) == top_most {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    anyhow::bail!("the window manager didn't change the state of window {window:#x}")
}

/// Sets `_NET_WM_WINDOW_OPACITY` (removed at 255, as `WS_EX_LAYERED` is), which a compositing manager applies.
pub fn set_opacity(handle: Handle, alpha: u8) -> anyhow::Result<()> {
    let x = X::connect().ok_or_else(|| anyhow::anyhow!("no X11 display"))?;
    let window = window_of(handle).ok_or_else(|| anyhow::anyhow!("no window"))?;
    // `check` waits for the server, so a window that closed meanwhile (BadWindow) is an error, not a silent success.
    if alpha == 255 {
        x.conn.delete_property(window, x.atoms._NET_WM_WINDOW_OPACITY)?.check()?;
    } else {
        x.conn.change_property32(PropMode::REPLACE, window, x.atoms._NET_WM_WINDOW_OPACITY, AtomEnum::CARDINAL, &[opacity_property(alpha)])?.check()?;
    }
    Ok(())
}

/// Whether the active window (`_NET_ACTIVE_WINDOW`) is in the state full screen windows have
/// (`_NET_WM_STATE_FULLSCREEN`), which the desktop's own window, as large as the screen, isn't. `None` on Wayland.
pub fn is_active_window_fullscreen() -> Option<bool> {
    let x = X::connect()?;
    let active = x.property32(x.root, x.atoms._NET_ACTIVE_WINDOW, 1).first().copied().filter(|&w| w != 0);
    Some(active.is_some_and(|w| x.property32(w, x.atoms._NET_WM_STATE, 64).contains(&x.atoms._NET_WM_STATE_FULLSCREEN)))
}

/// A process's name and its executable's file name: `/proc/<pid>/comm`, which the kernel cuts to 15 bytes, or the
/// executable's file name where that starts with it (`Process.ProcessName`), and the file name of `/proc/<pid>/exe`
/// (`WindowInfo.ProcessFileName`).
fn process(pid: u32) -> (String, String) {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let file = exe_file_name(&exe);
    (process_name(comm.trim_end_matches('\n'), file), file.to_string())
}

/// The file name of an executable's path; one replaced while it runs reads "name (deleted)".
fn exe_file_name(exe: &str) -> &str {
    let file = exe.rsplit('/').next().unwrap_or_default();
    file.strip_suffix(" (deleted)").unwrap_or(file)
}

fn process_name(comm: &str, file: &str) -> String {
    if comm.len() >= 15 && file.len() > comm.len() && file.starts_with(comm) { file.to_string() } else { comm.to_string() }
}

/// A text property: UTF-8 (`UTF8_STRING`, and `COMPOUND_TEXT` as far as it is ASCII), or Latin-1 (`STRING`), without
/// trailing NULs.
fn decode_text(bytes: &[u8], latin1: bool) -> String {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if latin1 { bytes.iter().map(|&b| b as char).collect() } else { String::from_utf8_lossy(bytes).into_owned() }
}

/// `WM_CLASS`: the instance and the class, each ended by a NUL.
fn split_wm_class(bytes: &[u8]) -> (String, String) {
    let mut parts = bytes.split(|&b| b == 0).map(|p| decode_text(p, true));
    (parts.next().unwrap_or_default(), parts.next().unwrap_or_default())
}

/// The rectangle of a window's size `g` with its top-left corner moved to `t` in root window pixels.
fn client_area(g: &GetGeometryReply, t: &TranslateCoordinatesReply) -> Rect {
    Rect::new(t.dst_x.into(), t.dst_y.into(), g.width.into(), g.height.into())
}

/// The client rectangle grown by `_NET_FRAME_EXTENTS` (left, right, top, bottom).
fn frame_rect(client: Rect, extents: &[u32]) -> Rect {
    let [left, right, top, bottom] = match extents {
        [l, r, t, b, ..] => [*l, *r, *t, *b].map(|v| v.min(i32::MAX as u32 / 4) as i32),
        _ => [0; 4],
    };
    Rect { x: client.x - left, y: client.y - top, width: client.width + left + right, height: client.height + top + bottom }
}

/// `_NET_WM_WINDOW_OPACITY` runs from 0 to 0xFFFFFFFF.
fn opacity_alpha(value: u32) -> u8 {
    (u64::from(value) * 255 / 0xFFFF_FFFF) as u8
}

fn opacity_property(alpha: u8) -> u32 {
    (u64::from(alpha) * 0xFFFF_FFFF / 255) as u32
}

/// The icons of `_NET_WM_ICON`: width, height, then that many ARGB pixels, for each size. Stops at the first one that
/// doesn't fit.
fn icons(values: &[u32]) -> Vec<(u32, u32, &[u32])> {
    let mut out = Vec::new();
    let mut rest = values;
    while let [w, h, tail @ ..] = rest {
        let Some(n) = (*w as usize).checked_mul(*h as usize).filter(|&n| n > 0 && n <= tail.len()) else { break };
        out.push((*w, *h, &tail[..n]));
        rest = &tail[n..];
    }
    out
}

/// The icon the list (20px) and the summary card (16px) draw best at up to 200% scaling: the smallest of at least
/// 32px, else the largest.
fn best_icon(values: &[u32]) -> Option<RgbaImage> {
    let all = icons(values);
    let chosen = all.iter().filter(|(w, h, _)| (*w).min(*h) >= 32).min_by_key(|(w, h, _)| w * h).or_else(|| all.iter().max_by_key(|(w, h, _)| w * h))?;
    let (w, h, pixels) = *chosen;
    let bytes = pixels.iter().flat_map(|&argb| [(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8]).collect();
    RgbaImage::from_raw(w, h, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_text_and_wm_class() {
        assert_eq!(decode_text(b"xterm\0", true), "xterm");
        assert_eq!(decode_text("caf\u{e9}".as_bytes(), false), "caf\u{e9}");
        assert_eq!(decode_text(&[b'c', b'a', b'f', 0xE9], true), "caf\u{e9}");
        assert_eq!(split_wm_class(b"xterm\0XTerm\0"), ("xterm".into(), "XTerm".into()));
        assert_eq!(split_wm_class(b"only"), ("only".into(), String::new()));
        assert_eq!(split_wm_class(b""), (String::new(), String::new()));
    }

    #[test]
    fn names_processes_by_comm_unless_it_was_cut() {
        assert_eq!(exe_file_name("/usr/bin/xterm"), "xterm");
        assert_eq!(exe_file_name("/usr/bin/gnome-system-monitor (deleted)"), "gnome-system-monitor");
        assert_eq!(exe_file_name(""), "");
        assert_eq!(process_name("xterm", "xterm"), "xterm");
        assert_eq!(process_name("bash", "python3.12"), "bash");
        assert_eq!(process_name("gnome-system-mo", "gnome-system-monitor"), "gnome-system-monitor");
        assert_eq!(process_name("gnome-system-mo", ""), "gnome-system-mo");
    }

    #[test]
    fn frames_and_points() {
        let client = Rect { x: 100, y: 50, width: 400, height: 300 };
        let frame = frame_rect(client, &[2, 3, 24, 4]);
        assert_eq!(frame, Rect { x: 98, y: 26, width: 405, height: 328 });
        assert_eq!(frame_rect(client, &[]), client);
        assert!(frame.contains(Point::new(98, 26)) && frame.contains(Point::new(502, 353)));
        assert!(!frame.contains(Point::new(503, 100)) && !frame.contains(Point::new(97, 100)));
    }

    #[test]
    fn opacity_maps_the_full_cardinal_range() {
        assert_eq!(opacity_alpha(0xFFFF_FFFF), 255);
        assert_eq!(opacity_alpha(0), 0);
        assert_eq!(opacity_alpha(opacity_property(128)), 128);
        assert_eq!(opacity_property(255), 0xFFFF_FFFF);
    }

    #[test]
    fn picks_the_smallest_icon_of_at_least_32px() {
        let mut values = vec![2, 1, 0xFF00_0000, 0xFF00_0000];
        values.extend([32, 32]);
        values.extend(std::iter::repeat_n(0x80FF_0000, 32 * 32));
        values.extend([48, 48]);
        values.extend(std::iter::repeat_n(0xFF00_FF00, 48 * 48));
        assert_eq!(icons(&values).len(), 3);
        let icon = best_icon(&values).unwrap();
        assert_eq!(icon.dimensions(), (32, 32));
        assert_eq!(icon.get_pixel(0, 0).0, [0xFF, 0, 0, 0x80]);
        // Only small ones: the largest. A size that runs past the data ends the list.
        assert_eq!(best_icon(&[1, 1, 0xFFFF_FFFF, 2, 2, 0, 0, 0, 0]).unwrap().dimensions(), (2, 2));
        assert_eq!(icons(&[4, 4, 1, 2]).len(), 0);
        assert_eq!(icons(&[0, 5]).len(), 0);
        assert!(best_icon(&[]).is_none());
    }
}
