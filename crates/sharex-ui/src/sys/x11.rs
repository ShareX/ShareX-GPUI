//! Window operations on X11 that GPUI has no call for (`native`), over ShareX's own connection to the X server GPUI
//! draws on: a window's place in desktop pixels with its frame, moving it, keeping it on top and off the taskbar,
//! taking its frame away, its owner, and the pointer and the desktop's work area. They follow the EWMH and ICCCM, which
//! every X11 window manager reads. Each one takes a GPUI window on X11 only: a Wayland window has no X window, so they
//! answer `None` or do nothing there.

use crate::window_place::{Screen, Startup};
use gpui::{Bounds, Pixels, Window};
use raw_window_handle::HasWindowHandle;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ClipOrdering, ConfigureWindowAux, ConnectionExt as _, EventMask, Gravity, InputFocus, KeyButMask,
    MapState, PropMode, Rectangle, StackMode, UnmapNotifyEvent, UNMAP_NOTIFY_EVENT,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// x, y, width, height in desktop pixels.
pub type Rect = (i32, i32, i32, i32);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_SUPPORTED,
        _NET_FRAME_EXTENTS,
        _NET_REQUEST_FRAME_EXTENTS,
        _NET_ACTIVE_WINDOW,
        _NET_WM_STATE,
        _NET_WM_MOVERESIZE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WORKAREA,
        _NET_CURRENT_DESKTOP,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_NORMAL,
        _MOTIF_WM_HINTS,
        _NET_WM_ICON,
        WM_STATE,
    }
}

struct X {
    conn: RustConnection,
    root: u32,
    atoms: Atoms,
    /// `_NET_WM_CM_Sn` of the screen: owned by the compositing manager while one runs.
    compositor: u32,
    /// Whether the window manager answers `_NET_REQUEST_FRAME_EXTENTS` (read once, when connecting).
    estimates_frames: bool,
    /// The windows whose frame was asked for already, so a window manager that doesn't answer is waited for once.
    frames_asked: Mutex<HashSet<u32>>,
    /// The windows made frameless ([`make_frameless`]): they have no frame even before the window manager has read
    /// that, which it may do after it framed them as it mapped them.
    frameless: Mutex<HashSet<u32>>,
    /// The windows [`set_topmost`] was called for, with whether it last kept them above the others.
    above: Mutex<HashMap<u32, bool>>,
    /// The windows that can't be resized ([`fixed_size_open`]), with whether they can be minimized.
    fixed: Mutex<HashMap<u32, bool>>,
    /// The frameless windows [`set_window_rect`] has had the window manager take in again ([`retake`]).
    retaken: Mutex<HashSet<u32>>,
    /// The windows that show ShareX's icon ([`set_icon_before_map`]).
    iconed: Mutex<HashSet<u32>>,
    /// The modeless dialogs and their owners ([`set_owner`], [`release_modeless_dialogs`]).
    modeless: Mutex<ModelessDialogs>,
}

/// The dialogs shown with C#'s `Show(owner)` (the icon pack prompt), each with its owner and whether it is off that
/// owner (`WM_TRANSIENT_FOR` taken away) until the owner is back on screen ([`release_modeless_dialogs`]).
#[derive(Debug, Default)]
struct ModelessDialogs(Vec<Modeless>);

#[derive(Debug)]
struct Modeless {
    dialog: u32,
    owner: u32,
    released: bool,
}

impl ModelessDialogs {
    /// Adds `dialog` on `owner`, already off it when its owner isn't on screen (`released`).
    fn add(&mut self, dialog: u32, owner: u32, released: bool) {
        self.0.retain(|m| m.dialog != dialog);
        self.0.push(Modeless { dialog, owner, released });
    }

    /// Whether `owner` has a dialog that is off it (`released`) or still on it.
    fn has(&self, owner: u32, released: bool) -> bool {
        self.0.iter().any(|m| m.owner == owner && m.released == released)
    }

    /// Marks the dialogs still on `owner` as off it and returns them.
    fn release(&mut self, owner: u32) -> Vec<u32> {
        let mut changed = Vec::new();
        for m in self.0.iter_mut().filter(|m| m.owner == owner && !m.released) {
            m.released = true;
            changed.push(m.dialog);
        }
        changed
    }

    /// Marks the dialogs off `owner` that are on screen (`shown`) as back on it and returns them. One the user minimized
    /// meanwhile stays off until the owner is next active, so it keeps its own taskbar entry.
    fn restore(&mut self, owner: u32, shown: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut changed = Vec::new();
        for m in self.0.iter_mut().filter(|m| m.owner == owner && m.released && shown(m.dialog)) {
            m.released = false;
            changed.push(m.dialog);
        }
        changed
    }

    /// Forgets the window: as a dialog, and as the owner of any. X may give a closed window's id to another one.
    fn forget(&mut self, id: u32) {
        self.0.retain(|m| m.dialog != id && m.owner != id);
    }

    /// Forgets the dialogs that are gone (`exists` false), and those of an owner that is gone.
    fn prune(&mut self, exists: impl Fn(u32) -> bool) {
        self.0.retain(|m| exists(m.dialog) && exists(m.owner));
    }
}

/// The connection, made on first use; `None` when the X server can't be reached.
fn x() -> Option<&'static X> {
    static X: OnceLock<Option<X>> = OnceLock::new();
    X.get_or_init(|| {
        let connect = || -> anyhow::Result<X> {
            let (conn, screen) = RustConnection::connect(None)?;
            let root = conn.setup().roots.get(screen).ok_or_else(|| anyhow::anyhow!("no X screen {screen}"))?.root;
            let atoms = Atoms::new(&conn)?.reply()?;
            let supported = conn.get_property(false, root, atoms._NET_SUPPORTED, AtomEnum::ATOM, 0, 1024)?.reply()?;
            let estimates_frames = supported.value32().is_some_and(|mut v| v.any(|a| a == atoms._NET_REQUEST_FRAME_EXTENTS));
            let compositor = conn.intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?.reply()?.atom;
            Ok(X {
                conn,
                root,
                atoms,
                compositor,
                estimates_frames,
                frames_asked: Mutex::new(HashSet::new()),
                frameless: Mutex::new(HashSet::new()),
                above: Mutex::new(HashMap::new()),
                fixed: Mutex::new(HashMap::new()),
                retaken: Mutex::new(HashSet::new()),
                iconed: Mutex::new(HashSet::new()),
                modeless: Mutex::new(ModelessDialogs::default()),
            })
        };
        connect().map_err(|e| log::warn!("X11 window operations are off: {e:#}")).ok()
    })
    .as_ref()
}

/// Opens [`x`]'s connection now on GPUI's X11 backend, so that the X screen's width it keeps is the one GPUI's display
/// was sized from at start-up, not the width after a later RandR resize ([`desktop_scale`]).
pub(crate) fn connect_early() {
    if x11_session() {
        let _ = x();
    }
}

/// Whether GPUI runs on X11 here: it takes Wayland when the session names a Wayland display.
pub(crate) fn x11_session() -> bool {
    is_x11_session(std::env::var_os("DISPLAY").as_deref(), std::env::var_os("WAYLAND_DISPLAY").as_deref())
}

/// [`x11_session`] for these values of `DISPLAY` and `WAYLAND_DISPLAY`.
fn is_x11_session(display: Option<&std::ffi::OsStr>, wayland_display: Option<&std::ffi::OsStr>) -> bool {
    let set = |v: Option<&std::ffi::OsStr>| v.is_some_and(|v| !v.is_empty());
    set(display) && !set(wayland_display)
}

/// The X window of a GPUI window (or of GPUI's platform window), when it is one.
fn window_id(window: &(impl HasWindowHandle + ?Sized)) -> Option<u32> {
    use raw_window_handle::RawWindowHandle;
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// The connection and the X window, for a GPUI window on X11.
fn target(window: &Window) -> Option<(&'static X, u32)> {
    let id = window_id(window)?;
    Some((x()?, id))
}

/// `_NET_FRAME_EXTENTS` (left, right, top, bottom): the frame the window manager put around a window. A window it
/// hasn't framed yet (one that just opened) is asked for with `_NET_REQUEST_FRAME_EXTENTS`, which the window manager
/// answers with the frame it will give it, waited for up to 100 ms, once per window. A window manager that doesn't
/// answer that (i3) sets the property as it takes the window in, which GPUI's map has already started: that is waited
/// for instead, so a window placed as it opens isn't put a frame off where it was asked to be (#1184). An
/// override-redirect window and a frameless one have no frame.
fn frame_extents(x: &X, id: u32) -> (i32, i32, i32, i32) {
    if x.frameless.lock().is_ok_and(|f| f.contains(&id)) {
        return (0, 0, 0, 0);
    }
    let read = || -> Option<(i32, i32, i32, i32)> {
        let reply = x.conn.get_property(false, id, x.atoms._NET_FRAME_EXTENTS, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
        let v: Vec<u32> = reply.value32()?.collect();
        (v.len() == 4).then(|| (v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32))
    };
    if let Some(extents) = read() {
        return extents;
    }
    let override_redirect = x.conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()).is_none_or(|a| a.override_redirect);
    let first = x.frames_asked.lock().map(|mut asked| asked.insert(id)).unwrap_or(false);
    if override_redirect || !first {
        return (0, 0, 0, 0);
    }
    if x.estimates_frames {
        let ask = ClientMessageEvent::new(32, id, x.atoms._NET_REQUEST_FRAME_EXTENTS, [0u32; 5]);
        if x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ask).is_err() || x.conn.flush().is_err() {
            return (0, 0, 0, 0);
        }
    }
    let until = Instant::now() + Duration::from_millis(100);
    while Instant::now() < until {
        if let Some(extents) = read() {
            return extents;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    (0, 0, 0, 0)
}

/// The window's outer rectangle (its frame included) from its client area and the frame around it.
pub(crate) fn outer_rect(client: Rect, (left, right, top, bottom): (i32, i32, i32, i32)) -> Rect {
    (client.0 - left, client.1 - top, client.2 + left + right, client.3 + top + bottom)
}

/// The client area to ask for so the outer rectangle is `outer`: with the default `NorthWest` gravity the window
/// manager puts the frame's top left where the client asks to be (ICCCM 4.1.2.3), and the client area is the rest.
pub(crate) fn client_request(outer: Rect, (left, right, top, bottom): (i32, i32, i32, i32)) -> Rect {
    (outer.0, outer.1, (outer.2 - left - right).max(1), (outer.3 - top - bottom).max(1))
}

/// The window's rectangle in desktop pixels, its frame included (as `GetWindowRect` gives it on Windows).
pub fn window_rect(window: &Window) -> Option<Rect> {
    let (x, id) = target(window)?;
    let rect = rect_of(x, id)?;
    remember_rect(rect, id);
    Some(rect)
}

/// The windows whose rectangles [`window_rect`] read last, newest last: a window centred on its owner is given only
/// the owner's rectangle ([`crate::window_place::centered_on_owner`]), which names the owner here.
static RECTS: Mutex<Vec<(Rect, u32)>> = Mutex::new(Vec::new());

fn remember_rect(rect: Rect, id: u32) {
    if let Ok(mut rects) = RECTS.lock() {
        rects.retain(|&(_, w)| w != id);
        rects.push((rect, id));
        if rects.len() > 16 {
            rects.remove(0);
        }
    }
}

/// The window whose rectangle [`window_rect`] last read as `rect`.
fn window_at(rect: Rect) -> Option<u32> {
    RECTS.lock().ok()?.iter().rev().find(|&&(r, _)| r == rect).map(|&(_, id)| id)
}

/// A window about to open that [`crate::window_place`] placed ([`note_startup`]) or opens maximized ([`note_maximized`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pending {
    /// The bounds it asked GPUI to open the window with, which name the window when it opens.
    pub bounds: Bounds<Pixels>,
    /// Where it goes; `None` leaves that to the window manager.
    pub startup: Option<Startup>,
    /// Whether it opens maximized.
    pub maximized: bool,
    /// The owner it is centred on, when known.
    pub owner: Option<u32>,
    pub noted: Instant,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// Notes that the window about to open with `bounds` is placed as `startup` says ([`place_before_map`]). A note that no
/// window took within 10 s is dropped (a window that wasn't opened, or opened with other bounds).
pub(crate) fn note_startup(bounds: Bounds<Pixels>, startup: Startup) {
    let owner = match startup {
        Startup::CenterOwner(rect) => window_at(rect),
        Startup::CenterScreen | Startup::CenterScreenOn(_) | Startup::Manual(_) => None,
    };
    if let Ok(mut pending) = PENDING.lock() {
        add_note(&mut pending, bounds, Instant::now(), |p| p.startup.is_none(), |p| (p.startup, p.owner) = (Some(startup), owner));
    }
}

/// Notes that the window about to open with `bounds` opens maximized ([`place_before_map`]).
pub(crate) fn note_maximized(bounds: Bounds<Pixels>) {
    if let Ok(mut pending) = PENDING.lock() {
        add_note(&mut pending, bounds, Instant::now(), |p| !p.maximized, |p| p.maximized = true);
    }
}

/// Adds to the newest note for a window opening with `bounds` when `open` says it still takes this part (one window can
/// be both placed and maximized, noted in either order), else makes a new note, with `set`; drops the notes older than
/// 10 s and keeps 16 at most.
pub(crate) fn add_note(pending: &mut Vec<Pending>, bounds: Bounds<Pixels>, now: Instant, open: impl Fn(&Pending) -> bool, set: impl FnOnce(&mut Pending)) {
    pending.retain(|p| now.duration_since(p.noted) < Duration::from_secs(10));
    match pending.iter().rposition(|p| p.bounds == bounds) {
        Some(at) if open(&pending[at]) => set(&mut pending[at]),
        _ => {
            let mut note = Pending { bounds, startup: None, maximized: false, owner: None, noted: now };
            set(&mut note);
            pending.push(note);
            if pending.len() > 16 {
                pending.remove(0);
            }
        }
    }
}

/// The newest note for a window opening with `bounds`, taken.
fn take_pending(bounds: Bounds<Pixels>) -> Option<Pending> {
    let mut pending = PENDING.lock().ok()?;
    pending.retain(|p| p.noted.elapsed() < Duration::from_secs(10));
    let at = pending.iter().rposition(|p| p.bounds == bounds)?;
    Some(pending.remove(at))
}

/// The monitors as Avalonia's X11 backend lists them (`X11Screens`): RandR 1.5's active monitors, each with the part of
/// the desktop's work area on it as its working area (the whole monitor when that part is empty); the root window as
/// one monitor where RandR 1.5 isn't there. The work area is the first desktop's, as Avalonia reads only the first four
/// values of `_NET_WORKAREA`.
fn screens(x: &X) -> Vec<Screen> {
    let work = desktop_work_area(x, 0);
    let screen = |bounds: Rect, primary: bool| Screen { bounds, working_area: working_area(bounds, work), primary };
    let monitors = || -> Option<Vec<Screen>> {
        let version = x.conn.randr_query_version(1, 5).ok()?.reply().ok()?;
        if (version.major_version, version.minor_version) < (1, 5) {
            return None;
        }
        let reply = x.conn.randr_get_monitors(x.root, true).ok()?.reply().ok()?;
        Some(reply.monitors.iter().map(|m| screen((m.x.into(), m.y.into(), m.width.into(), m.height.into()), m.primary)).collect())
    };
    monitors().unwrap_or_else(|| {
        let root = x.conn.get_geometry(x.root).ok().and_then(|c| c.reply().ok());
        // Avalonia's fallback screen is the primary one.
        root.map(|g| vec![screen((0, 0, g.width.into(), g.height.into()), true)]).unwrap_or_default()
    })
}

/// A monitor's working area: the part of the desktop's work area `work` on it (`PixelRect.Intersect`), or the whole
/// monitor when that is empty or there is no work area (`X11Screen.UpdateWorkArea`).
pub(crate) fn working_area(monitor: Rect, work: Option<Rect>) -> Rect {
    let Some((wx, wy, ww, wh)) = work else { return monitor };
    let (mx, my, mw, mh) = monitor;
    let (left, top) = (mx.max(wx), my.max(wy));
    let (right, bottom) = ((mx + mw).min(wx + ww), (my + mh).min(wy + wh));
    if right > left && bottom > top { (left, top, right - left, bottom - top) } else { monitor }
}

/// Puts a window GPUI has just made, and not mapped yet, where [`crate::window_place`] noted it goes
/// ([`note_startup`]), as Avalonia's X11 backend places a window before it maps it: it works out the top left corner
/// ([`crate::window_place::unframed_origin`]; a remembered position as it is), says in the size hints that the program
/// asked for that place and size (`PPosition`, `PSize`), and moves the window there (`XConfigureWindow`); the window
/// manager then puts the frame's top left corner there as it maps it. A window centred on its owner belongs to it
/// (`WM_TRANSIENT_FOR`, as Avalonia's `SetParent`) of the normal type (Avalonia gives every window
/// `_NET_WM_WINDOW_TYPE_NORMAL`), unless GPUI gave it a type of its own: a tiling window manager floats a window that has
/// an owner, as it floats C#'s dialogs. An owner that isn't on screen is left out, as [`set_owner`] does. A window that
/// opens maximized ([`note_maximized`]) has `_NET_WM_STATE_MAXIMIZED_VERT` and `_HORZ` in its `_NET_WM_STATE`, which the
/// window manager reads as it maps it (EWMH: a client sets the property itself on a window that isn't mapped), as
/// Avalonia's `ChangeWMAtoms` does before the map; GPUI's own request (`zoom`) is a client message, which window managers
/// ignore for a window they don't have yet (#1248). A window that wasn't noted is left to the window manager.
pub(crate) fn place_before_map(window: &dyn gpui::PlatformWindow, bounds: Bounds<Pixels>) {
    let Some(id) = window_id(window) else { return };
    let Some(pending) = take_pending(bounds) else { return };
    let Some(x) = x() else { return };
    if pending.maximized {
        if !change_state(x, id, true, [x.atoms._NET_WM_STATE_MAXIMIZED_VERT, x.atoms._NET_WM_STATE_MAXIMIZED_HORZ]) {
            log::warn!("opening X window {id:#x} maximized failed");
        }
        log::debug!("X window {id:#x} opens maximized");
    }
    let Some(startup) = pending.startup else {
        sync(x);
        return;
    };
    let Some(geometry) = x.conn.get_geometry(id).ok().and_then(|c| c.reply().ok()) else { return };
    let size = (i32::from(geometry.width), i32::from(geometry.height));
    let screens = screens(x);
    let Some((left, top)) = crate::window_place::unframed_origin(startup, &screens, size) else {
        log::debug!("no screen to place X window {id:#x} on ({startup:?}); the window manager places it");
        return;
    };
    let mut hints = WmSizeHints::get_normal_hints(&x.conn, id).ok().and_then(|c| c.reply().ok()).flatten().unwrap_or_default();
    hints.position = Some((WmSizeHintsSpecification::ProgramSpecified, left, top));
    hints.size = Some((WmSizeHintsSpecification::ProgramSpecified, size.0, size.1));
    let placed = hints.set_normal_hints(&x.conn, id).is_ok() && x.conn.configure_window(id, &ConfigureWindowAux::new().x(left).y(top)).is_ok();
    let owner = pending.owner.filter(|&owner| owner != id && viewable(x, owner));
    if let Some(owner) = owner {
        let _ = x.conn.change_property32(PropMode::REPLACE, id, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[owner]);
        let typed = x.conn.get_property(false, id, x.atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, 0, 1).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.value_len > 0);
        if !typed {
            let _ = x.conn.change_property32(PropMode::REPLACE, id, x.atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[x.atoms._NET_WM_WINDOW_TYPE_NORMAL]);
        }
        // An owner kept above the others puts the window in that layer too, as on Windows ([`set_owner`]).
        if keeps_above(x, owner) {
            change_state(x, id, true, [x.atoms._NET_WM_STATE_ABOVE, 0]);
        }
    }
    if !placed || !sync(x) {
        log::warn!("placing X window {id:#x} failed");
        return;
    }
    log::debug!("X window {id:#x} ({}x{}) placed at {left},{top} ({startup:?}, owner {owner:#x?}) before its map", size.0, size.1);
}

/// Waits until the X server has handled what was sent on ShareX's connection: GPUI maps the window on a connection of
/// its own, and the server could take that map before the hints and the state set here otherwise. Returns whether it
/// answered.
fn sync(x: &X) -> bool {
    x.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).is_some()
}

/// Whether the window is override-redirect (GPUI's `PopUp`), which the window manager doesn't manage.
fn override_redirect(x: &X, id: u32) -> bool {
    x.conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.override_redirect)
}

/// Whether the window is on screen (mapped, and its parents too).
fn viewable(x: &X, id: u32) -> bool {
    x.conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE)
}

/// Puts a mapped window that [`crate::window_place`] placed as it opened where Avalonia's X11 backend would have put it
/// at its client size `size` (device pixels), now that the window knows that size (`SizeToContent`): the window's
/// frame's top left corner at [`crate::window_place::unframed_origin`], its client area `size`. Returns whether the
/// window is an X window and there was a screen to place it on.
pub fn place_unframed(window: &Window, startup: Startup, size: (i32, i32)) -> bool {
    let Some((x, id)) = target(window) else { return false };
    let Some((left, top)) = crate::window_place::unframed_origin(startup, &screens(x), size) else { return false };
    let (l, r, t, b) = frame_extents(x, id);
    set_window_rect(window, (left, top, size.0 + l + r, size.1 + t + b))
}

/// [`place_unframed`] for a window that sizes to its content and fits its screen (the start screen's
/// `FitToWorkingArea`, which runs once Avalonia has placed it): on the screen with the largest part of it, a window
/// taller than the working area is cut to it and its top goes to the working area's top
/// ([`crate::window_place::fit_to_working_area`]). Returns the client height it got (device pixels), `None` where it
/// isn't an X window or there was no screen to place it on.
pub fn place_unframed_fitted(window: &Window, startup: Startup, size: (i32, i32)) -> Option<i32> {
    let (x, id) = target(window)?;
    let screens = screens(x);
    let origin = crate::window_place::unframed_origin(startup, &screens, size)?;
    let (l, r, t, b) = frame_extents(x, id);
    let (origin, height) = crate::window_place::fit_to_working_area(&screens, origin, size, (l + r, t + b)).unwrap_or((origin, size.1));
    set_window_rect(window, (origin.0, origin.1, size.0 + l + r, height + t + b)).then_some(height)
}

/// The monitors' bounds in desktop pixels, as [`screens`] lists them, on X11.
pub(crate) fn monitors() -> Option<Vec<Rect>> {
    if !x11_session() {
        return None;
    }
    Some(screens(x()?).iter().map(|s| s.bounds).collect())
}

/// Desktop pixels a GPUI pixel: the X screen's width over that of GPUI's display, `display` (GPUI divides the X screen
/// by its scale factor). Both widths are the ones the X server gave as it connected (its setup): GPUI's display keeps
/// that width when RandR resizes the screen (a monitor turned off), so the root window's width now would give another
/// scale, and a remembered position on the monitor that went would seem to be on screen (#1243).
pub(crate) fn desktop_scale(display: Bounds<Pixels>) -> Option<f32> {
    let x = x()?;
    let width = x.conn.setup().roots.iter().find(|s| s.root == x.root)?.width_in_pixels;
    let logical = f32::from(display.size.width);
    (logical > 0.0 && width > 0).then(|| f32::from(width) / logical)
}

/// The bounds of the monitor under the pointer (`ScreenFromPoint`), on X11.
pub(crate) fn monitor_at_pointer() -> Option<Rect> {
    let (at, _) = pointer()?;
    crate::window_place::screen_from_point(&screens(x()?), at).map(|s| s.bounds)
}

/// The monitor a window is on (`ScreenFromWindow`: the one with the largest part of its frame): `None` when it isn't an X
/// window, `Some(None)` when it isn't on screen (unmapped or minimized) or on no monitor.
pub(crate) fn monitor_of(window: &Window) -> Option<Option<Rect>> {
    let (x, id) = target(window)?;
    if !viewable(x, id) {
        return Some(None);
    }
    Some(rect_of(x, id).and_then(|rect| crate::window_place::screen_from_rect(&screens(x), rect).map(|s| s.bounds)))
}

fn rect_of(x: &X, id: u32) -> Option<Rect> {
    // The frame first: waiting for it lets the window manager finish taking the window in, which may resize it.
    let extents = frame_extents(x, id);
    let geometry = x.conn.get_geometry(id).ok()?.reply().ok()?;
    let at = x.conn.translate_coordinates(id, x.root, 0, 0).ok()?.reply().ok()?;
    let client = (at.dst_x as i32, at.dst_y as i32, geometry.width as i32, geometry.height as i32);
    Some(outer_rect(client, extents))
}

/// Moves and sizes the window so its outer rectangle is `rect` (desktop pixels). Its size hints say the place and size
/// were asked for, so a window manager that hasn't placed the window yet puts it there rather than where it would
/// choose (ICCCM `USPosition`); one that has, moves it as asked. The window manager does that after this returns, so
/// it waits for the window to get there, up to 50 ms: the next [`window_rect`] (the next arrow key, or a size the app
/// corrects right after) would read the old place otherwise and undo the move. Returns whether the window is an X window.
pub fn set_window_rect(window: &Window, rect: Rect) -> bool {
    let Some((x, id)) = target(window) else { return false };
    let (cx, cy, cw, ch) = client_request(rect, frame_extents(x, id));
    let mut hints = WmSizeHints::get_normal_hints(&x.conn, id).ok().and_then(|c| c.reply().ok()).flatten().unwrap_or_default();
    hints.position = Some((WmSizeHintsSpecification::UserSpecified, cx, cy));
    hints.size = Some((WmSizeHintsSpecification::UserSpecified, cw, ch));
    hints.win_gravity = Some(Gravity::NORTH_WEST);
    let frameless = x.frameless.lock().is_ok_and(|f| f.contains(&id));
    if frameless || is_fixed(x, id) {
        // A fixed size, as Avalonia gives a window that can't be resized (`CanResize="False"`): window managers offer no
        // resizing for it, and tiling ones (i3) float it rather than tile it. The new size, so the window manager
        // doesn't hold the window to the old one.
        hints = fixed_size_hints(hints, (cw, ch));
    }
    // A frameless window is taken in again once, the first time it is placed.
    let retaking = frameless && x.retaken.lock().is_ok_and(|mut r| r.insert(id));
    let configure = ConfigureWindowAux::new().x(cx).y(cy).width(cw as u32).height(ch as u32);
    let sent = hints.set_normal_hints(&x.conn, id).is_ok() && x.conn.configure_window(id, &configure).is_ok();
    if !sent || x.conn.flush().is_err() {
        log::warn!("moving X window {id:#x} failed");
        return true;
    }
    // Asked again once the window manager has it back: i3 floats it 2 x 18 px off its hinted place (the room for a
    // border and title it then leaves out, as the window has none). The window manager handles the request after the map.
    if retaking && retake(x, id) && (x.conn.configure_window(id, &configure).is_err() || x.conn.flush().is_err()) {
        log::warn!("moving X window {id:#x} failed");
    }
    let arrived = || wait_for(Duration::from_millis(50), || rect_of(x, id).is_none_or(|now| now == rect));
    if !arrived()
        && let Some(now) = rect_of(x, id)
        && let Some((dx, dy)) = client_placed_at_request(rect, now, frame_extents(x, id))
    {
        // The window manager put the client where the frame was asked to go, a frame's width off (i3 does that for a
        // floating window, whatever its gravity), so the options window sat 18 px above the pin's centre (#1184).
        let again = ConfigureWindowAux::new().x(cx + dx).y(cy + dy);
        if x.conn.configure_window(id, &again).is_err() || x.conn.flush().is_err() {
            log::warn!("moving X window {id:#x} failed");
        } else {
            arrived();
        }
    }
    true
}

/// When a window asked to have its outer rectangle at `asked` ended up at `got` with the frame `(left, right, top,
/// bottom)` around it, whether the window manager put its client area, not its frame, where the frame was asked to go
/// (it ignored the `NorthWest` gravity): the offset to add to the client's request so the frame gets there.
pub(crate) fn client_placed_at_request(asked: Rect, got: Rect, (left, _, top, _): (i32, i32, i32, i32)) -> Option<(i32, i32)> {
    ((left, top) != (0, 0) && got == (asked.0 - left, asked.1 - top, asked.2, asked.3)).then_some((left, top))
}

/// `hints` with the size fixed at `size` (device pixels), as Avalonia's `UpdateSizeHints` gives a window that can't be
/// resized: the minimum and the maximum both that size (`PMinSize`, `PMaxSize`), steps of one pixel (`PResizeInc`).
/// Window managers offer no resizing for it, and tiling ones (i3) float it rather than tile it. What else the hints say
/// (the place and size asked for, the gravity) is kept.
pub(crate) fn fixed_size_hints(mut hints: WmSizeHints, size: (i32, i32)) -> WmSizeHints {
    hints.min_size = Some(size);
    hints.max_size = Some(size);
    hints.size_increment = Some((1, 1));
    hints
}

/// `_MOTIF_WM_HINTS` for a window that can't be resized, as Avalonia's `UpdateMotifHints` writes it: functions and
/// decorations both given (flags 3), every function but resizing and maximizing (Avalonia's `CanMaximize` is false
/// whenever `CanResize` is), and minimizing only when the window can be minimized; the frame's border, title and menu
/// with the same buttons, or no frame at all for a window that draws its own or has none.
pub(crate) fn fixed_motif_hints(framed: bool, minimizable: bool) -> [u32; 5] {
    // MWM_FUNC_MOVE, _MINIMIZE, _CLOSE; MWM_DECOR_BORDER, _TITLE, _MENU, _MINIMIZE.
    let (mut functions, mut decorations) = (4 | 8 | 32, 2 | 8 | 16 | 32);
    if !minimizable {
        functions &= !8;
        decorations &= !32;
    }
    if !framed {
        decorations = 0;
    }
    // MWM_HINTS_FUNCTIONS | MWM_HINTS_DECORATIONS, then the input mode and the status, unused.
    [1 | 2, functions, decorations, 0, 0]
}

/// Gives the window a maximum size (device pixels) in its size hints (`PMaxSize`), as Avalonia's `UpdateSizeHints` does
/// for `MaxWidth` and `MaxHeight`; what else the hints say (GPUI's minimum size, a place asked for) is kept. Returns
/// whether the window is an X window.
pub fn set_max_size(window: &Window, size: (i32, i32)) -> bool {
    let Some((x, id)) = target(window) else { return false };
    let mut hints = WmSizeHints::get_normal_hints(&x.conn, id).ok().and_then(|c| c.reply().ok()).flatten().unwrap_or_default();
    hints.max_size = Some(max_size_hint(hints.min_size, size));
    if hints.set_normal_hints(&x.conn, id).is_err() || x.conn.flush().is_err() {
        log::warn!("setting the maximum size of X window {id:#x} failed");
    }
    true
}

/// The maximum size hint for `max`, never below the minimum size the hints already give.
pub(crate) fn max_size_hint(min: Option<(i32, i32)>, max: (i32, i32)) -> (i32, i32) {
    let (min_w, min_h) = min.unwrap_or((0, 0));
    (max.0.max(min_w), max.1.max(min_h))
}

/// Whether the window was opened as one that can't be resized ([`fixed_size_open`]).
fn is_fixed(x: &X, id: u32) -> bool {
    x.fixed.lock().is_ok_and(|f| f.contains_key(&id))
}

/// Gives a window GPUI has just made with `is_resizable: false`, not mapped yet, a fixed size at the size it was made
/// with ([`fixed_size_hints`]), as Avalonia's X11 backend does before it maps a window that can't be resized
/// (`CanResize="False"`). GPUI's X11 backend reads only the minimum size from the window's parameters, so without this
/// a tiling window manager tiled such a window when it had no owner (the upload confirmations on i3, #1258). An
/// override-redirect window (GPUI's pop-up) is left alone, as Avalonia leaves it: no window manager reads its hints.
/// Returns the X window when it is one that got the hints, for [`fixed_size_resize`], [`fixed_size_decorations`] and
/// [`window_closed`].
pub(crate) fn fixed_size_open(window: &dyn gpui::PlatformWindow, minimizable: bool) -> Option<u32> {
    let id = window_id(window)?;
    let x = x()?;
    let attributes = x.conn.get_window_attributes(id).ok()?.reply().ok()?;
    if attributes.override_redirect {
        return None;
    }
    let geometry = x.conn.get_geometry(id).ok()?.reply().ok()?;
    if let Ok(mut fixed) = x.fixed.lock() {
        fixed.insert(id, minimizable);
    }
    if !set_fixed_size(x, id, (i32::from(geometry.width), i32::from(geometry.height))) {
        log::warn!("fixing the size of X window {id:#x} failed");
    }
    Some(id)
}

/// Fixes a window's size at `size` in its size hints, read back and written again so the rest stays.
fn set_fixed_size(x: &X, id: u32, size: (i32, i32)) -> bool {
    let hints = WmSizeHints::get_normal_hints(&x.conn, id).ok().and_then(|c| c.reply().ok()).flatten().unwrap_or_default();
    fixed_size_hints(hints, size).set_normal_hints(&x.conn, id).is_ok()
}

/// Fixes a window that can't be resized at its new size `size` (device pixels) before GPUI resizes it, as Avalonia's
/// `Resize` updates the size hints before it configures the window: the window manager would hold it to the old size
/// otherwise, as the hints ask (a window that sizes to its content and grows after it is shown). Waits until the X
/// server has the hints, as GPUI resizes the window on a connection of its own.
pub(crate) fn fixed_size_resize(id: u32, size: (i32, i32)) {
    let Some(x) = x() else { return };
    if !set_fixed_size(x, id, size) || !sync(x) {
        log::warn!("fixing the size of X window {id:#x} at {}x{} failed", size.0, size.1);
    }
}

/// Writes a window's `_MOTIF_WM_HINTS` for a window that can't be resized ([`fixed_motif_hints`]) after GPUI wrote its
/// own (all decorations, every function), `framed` when the window manager draws its frame.
pub(crate) fn fixed_size_decorations(id: u32, framed: bool) {
    let Some(x) = x() else { return };
    write_motif_hints(x, id, framed);
}

fn write_motif_hints(x: &X, id: u32, framed: bool) -> bool {
    let minimizable = x.fixed.lock().ok().and_then(|f| f.get(&id).copied()).unwrap_or(true);
    let hints = fixed_motif_hints(framed, minimizable);
    x.conn.change_property32(PropMode::REPLACE, id, x.atoms._MOTIF_WM_HINTS, x.atoms._MOTIF_WM_HINTS, &hints).is_ok()
}

/// `_MOTIF_WM_HINTS` for a window that draws its own frame (`crate::own_frame`), as Avalonia's `UpdateMotifHints`
/// writes them for a window with `WindowDecorations="BorderOnly"`, which it draws itself on X11: functions and
/// decorations given (flags 3), every function (resizing, moving, minimizing, maximizing, closing) and no decorations,
/// so the window manager draws no frame around it.
pub(crate) const OWN_FRAME_MOTIF_HINTS: [u32; 5] = [1 | 2, 2 | 4 | 8 | 16 | 32, 0, 0, 0];

/// The X window of a window GPUI has just made, not mapped yet, when it is one the window manager would frame (not
/// GPUI's override-redirect pop-up): if it asks for client decorations, its `_MOTIF_WM_HINTS` become
/// [`OWN_FRAME_MOTIF_HINTS`] once GPUI has written its own ([`own_frame_decorations`]).
pub(crate) fn own_frame_open(window: &dyn gpui::PlatformWindow) -> Option<u32> {
    let id = window_id(window)?;
    let x = x()?;
    let attributes = x.conn.get_window_attributes(id).ok()?.reply().ok()?;
    (!attributes.override_redirect).then_some(id)
}

/// Keeps the window off the taskbar (`_NET_WM_STATE_SKIP_TASKBAR`), as Avalonia's X11 backend does for
/// `ShowInTaskbar="False"`; it stays on the pager, which Avalonia doesn't ask to skip. An override-redirect window is
/// never on the taskbar and is left alone. Returns whether the window is an X window.
pub fn skip_taskbar(window: &Window) -> bool {
    let Some((x, id)) = target(window) else { return false };
    if override_redirect(x, id) {
        return true;
    }
    if !change_state(x, id, true, [x.atoms._NET_WM_STATE_SKIP_TASKBAR, 0]) {
        log::warn!("keeping X window {id:#x} off the taskbar failed");
    }
    true
}

/// Takes the window manager's frame away from a window that draws its own (`crate::own_frame`), after GPUI's
/// `request_decorations`. GPUI asks for no frame only when a compositor draws shadows and the window manager reads
/// `_GTK_FRAME_EXTENTS` (not openbox or i3); Avalonia asks for none whatever runs, and draws its border and resize grips
/// itself, as the window does (#1461).
pub(crate) fn own_frame_decorations(id: u32) {
    let Some(x) = x() else { return };
    let sent = x.conn.change_property32(PropMode::REPLACE, id, x.atoms._MOTIF_WM_HINTS, x.atoms._MOTIF_WM_HINTS, &OWN_FRAME_MOTIF_HINTS).is_ok();
    if !sent || x.conn.flush().is_err() {
        log::warn!("taking the frame from X window {id:#x} failed");
    }
}

/// Waits until the X server has what was sent on ShareX's connection, before GPUI maps a window on its own.
pub(crate) fn before_map() {
    if let Some(x) = x() {
        sync(x);
    }
}

/// The sizes of ShareX's icon in a window's `_NET_WM_ICON`: the window manager picks the one that fits its title bar,
/// taskbar or switcher, as from Avalonia's `WindowIcon`.
const ICON_SIZES: [u32; 5] = [16, 32, 48, 64, 128];

/// `_NET_WM_ICON` for these images: each one's width and height, then its pixels as ARGB, row by row (EWMH).
pub(crate) fn net_wm_icon(images: &[image::RgbaImage]) -> Vec<u32> {
    let mut data = Vec::with_capacity(images.iter().map(|i| 2 + (i.width() * i.height()) as usize).sum());
    for image in images {
        data.extend([image.width(), image.height()]);
        data.extend(image.pixels().map(|p| u32::from_be_bytes([p[3], p[0], p[1], p[2]])));
    }
    data
}

/// Sets ShareX's icon ([`crate::window_icon`]) as the window's `_NET_WM_ICON`; whether the server took it. Nothing
/// while the app gave none.
fn set_icon(x: &X, id: u32) -> bool {
    let images: Vec<_> = ICON_SIZES.iter().filter_map(|&size| crate::window_icon::image(size)).collect();
    if images.is_empty() {
        return true;
    }
    let data = net_wm_icon(&images);
    x.conn.change_property32(PropMode::REPLACE, id, x.atoms._NET_WM_ICON, AtomEnum::CARDINAL, &data).is_ok_and(|c| c.check().is_ok())
}

/// Gives the window GPUI has just made ShareX's icon before GPUI maps it (Avalonia's `Window.Icon`).
pub(crate) fn set_icon_before_map(window: &dyn gpui::PlatformWindow) {
    let Some(id) = window_id(window) else { return };
    let Some(x) = x() else { return };
    if set_icon(x, id) {
        if let Ok(mut iconed) = x.iconed.lock() {
            iconed.insert(id);
        }
    } else {
        log::warn!("setting the icon of X window {id:#x} failed");
    }
}

/// Gives every open window ShareX's icon again, now that it changed. A window that is gone is forgotten.
pub(crate) fn refresh_icons() {
    let Some(x) = x() else { return };
    let ids: Vec<u32> = x.iconed.lock().map(|i| i.iter().copied().collect()).unwrap_or_default();
    let gone: Vec<u32> = ids.into_iter().filter(|&id| !set_icon(x, id)).collect();
    if let Ok(mut iconed) = x.iconed.lock() {
        for id in gone {
            iconed.remove(&id);
        }
    }
    let _ = x.conn.flush();
}

/// Forgets a window ShareX wrapped (one that can't be resized, or that draws its own frame) once it is gone, as X may
/// give its id to another window.
pub(crate) fn window_closed(id: u32) {
    let Some(x) = x() else { return };
    if let Ok(mut fixed) = x.fixed.lock() {
        fixed.remove(&id);
    }
    for set in [&x.frameless, &x.retaken, &x.frames_asked, &x.iconed] {
        if let Ok(mut set) = set.lock() {
            set.remove(&id);
        }
    }
    if let Ok(mut above) = x.above.lock() {
        above.remove(&id);
    }
    if let Ok(mut dialogs) = x.modeless.lock() {
        dialogs.forget(id);
    }
}

/// Whether a `WM_STATE` property (its first value, `None` when the window has none) says a window manager has the
/// window: Normal (1) or Iconic (3), not Withdrawn (0).
pub(crate) fn wm_has_window(state: Option<u32>) -> bool {
    state.is_some_and(|s| s != 0)
}

fn wm_state(x: &X, id: u32) -> Option<u32> {
    let reply = x.conn.get_property(false, id, x.atoms.WM_STATE, x.atoms.WM_STATE, 0, 2).ok()?.reply().ok()?;
    reply.value32()?.next()
}

/// Whether a window manager has put the window in a frame of its own (its parent isn't the root any more).
fn reparented(x: &X, id: u32) -> bool {
    x.conn.query_tree(id).ok().and_then(|c| c.reply().ok()).is_some_and(|tree| tree.parent != x.root)
}

/// Whether the window has the keyboard: the input focus, or the window manager's active window.
fn focused(x: &X, id: u32) -> bool {
    let input = x.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).is_some_and(|f| f.focus == id);
    input
        || x.conn
            .get_property(false, x.root, x.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.value32().and_then(|mut v| v.next()) == Some(id))
}

/// Waits up to `limit` for `done`.
fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Has the window manager take the window in again, now that it has a fixed size. GPUI maps a window before the app
/// can set anything on it, and a window manager that decides once, as it takes a window in, whether to tile or float
/// it (i3 floats one whose size is fixed) has decided by then: i3 tiled the pinned image every time (#1179). ICCCM
/// 4.1.4: the window is withdrawn (unmapped, with the synthetic `UnmapNotify` for a reparenting window manager), which
/// the window manager confirms by taking `WM_STATE` away or setting it to Withdrawn, and mapped again, so the window
/// manager reads its hints as for a new window. That is done whatever the window manager is: one can't tell whether it
/// read the hints before they were set (i3 reads them before it sets `WM_STATE`), and one that floats every window
/// (openbox) just shows it again. A window no window manager takes in within 100 ms is left as GPUI mapped it. Returns
/// whether the window was mapped again.
fn retake(x: &X, id: u32) -> bool {
    // The window manager may still be on GPUI's map: waited for, briefly. A reparenting one that has the window may not
    // have set `WM_STATE` (i3 sets it only when it shows the window, not behind a fullscreen one), so a window it has
    // put in its frame counts too.
    let managed = || wm_has_window(wm_state(x, id)) || reparented(x, id);
    if !wait_for(Duration::from_millis(100), managed) {
        log::debug!("X window {id:#x} isn't managed yet; its size hints are read when it is");
        return false;
    }
    // The window manager takes `_NET_WM_STATE` away from a withdrawn window (the EWMH asks it to; openbox does), so the
    // states ShareX asked for are put back before it is mapped again: a frameless window is off the taskbar and the
    // pager, and above the others while `set_topmost` says so. They aren't read back from the window, which may not
    // show a state the window manager hasn't handled yet.
    // Whether the window manager gave it the keyboard as a new window (it may do that just after `WM_STATE`), which it
    // gets back after the new map. One that didn't (i3 behind a fullscreen window) isn't asked to: that would end the
    // fullscreen.
    let had_focus = wait_for(Duration::from_millis(50), || focused(x, id));
    let mut states = vec![x.atoms._NET_WM_STATE_SKIP_TASKBAR, x.atoms._NET_WM_STATE_SKIP_PAGER];
    if x.above.lock().is_ok_and(|above| above.get(&id) == Some(&true)) {
        states.push(x.atoms._NET_WM_STATE_ABOVE);
    }
    let unmapped = UnmapNotifyEvent { response_type: UNMAP_NOTIFY_EVENT, sequence: 0, event: x.root, window: id, from_configure: false };
    let sent = x.conn.unmap_window(id).is_ok()
        && x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, unmapped).is_ok()
        && x.conn.flush().is_ok();
    if !sent {
        log::warn!("withdrawing X window {id:#x} failed");
        return false;
    }
    let withdrawn = wait_for(Duration::from_millis(200), || !managed());
    let restored = x.conn.change_property32(PropMode::REPLACE, id, x.atoms._NET_WM_STATE, AtomEnum::ATOM, &states).is_ok();
    // A window mapped the second time isn't given the keyboard as a new one is (openbox keeps it where it was), so a
    // window that had it asks for it again, as GPUI's `activate` does (an application's request, at the current time).
    let activate = ClientMessageEvent::new(32, id, x.atoms._NET_ACTIVE_WINDOW, [1, 0, 0, 0, 0]);
    let mapped = restored && x.conn.map_window(id).is_ok();
    let activated =
        !had_focus || x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, activate).is_ok();
    if !mapped || !activated || x.conn.flush().is_err() {
        log::warn!("mapping X window {id:#x} again failed");
        return false;
    }
    log::debug!("X window {id:#x} taken in again for its fixed size (withdrawn: {withdrawn}, had the keyboard: {had_focus})");
    true
}

/// Adds `states` to the window's `_NET_WM_STATE`, or takes them off. A window the window manager hasn't mapped yet
/// gets them in its property, which the window manager reads when it maps it; a mapped one is asked with a client
/// message, as the EWMH says. Both are done for a window still being mapped, so neither order misses.
fn change_state(x: &X, id: u32, add: bool, states: [u32; 2]) -> bool {
    let mapped = x.conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE);
    if !mapped {
        let current: Vec<u32> = x
            .conn
            .get_property(false, id, x.atoms._NET_WM_STATE, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default();
        let next = changed_states(current, add, states);
        let _ = x.conn.change_property32(PropMode::REPLACE, id, x.atoms._NET_WM_STATE, AtomEnum::ATOM, &next);
    }
    // `_NET_WM_STATE_ADD` (1) or `_REMOVE` (0), the two states, and 1: the request comes from an application.
    let message = ClientMessageEvent::new(32, id, x.atoms._NET_WM_STATE, [u32::from(add), states[0], states[1], 1, 0]);
    let sent = x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, message).is_ok();
    sent && x.conn.flush().is_ok()
}

/// `current`, a window's `_NET_WM_STATE`, with `states` added or taken off (0 is no state), as Avalonia's
/// `ChangeWMAtoms` writes it to a window that isn't mapped yet.
pub(crate) fn changed_states(mut current: Vec<u32>, add: bool, states: [u32; 2]) -> Vec<u32> {
    for state in states.into_iter().filter(|&s| s != 0) {
        if add && !current.contains(&state) {
            current.push(state);
        } else if !add {
            current.retain(|&s| s != state);
        }
    }
    current
}

/// Cancels a move or resize the window manager was asked for (`_NET_WM_MOVERESIZE`, GPUI's `start_window_move` and
/// `start_window_resize`) when the button's release reached the window instead of the window manager: it took the
/// request after the button went up, and openbox then moved the window with the pointer until the next click (#1166).
/// `_NET_WM_MOVERESIZE_CANCEL`, which GPUI has no call for. Returns whether the window is an X window.
pub fn cancel_move_resize(window: &Window) -> bool {
    let Some((x, id)) = target(window) else { return false };
    // x_root, y_root (unused for a cancel), _NET_WM_MOVERESIZE_CANCEL (11), button 1, source: an application (1).
    let message = ClientMessageEvent::new(32, id, x.atoms._NET_WM_MOVERESIZE, [0, 0, 11, 1, 1]);
    let sent = x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, message).is_ok();
    if !sent || x.conn.flush().is_err() {
        log::warn!("cancelling the move of X window {id:#x} failed");
    }
    true
}

/// Whether the window is kept above the others: as [`set_topmost`] last asked for a window of ShareX's, which the window
/// manager may not show yet (or ever: i3 ignores it), else as its `_NET_WM_STATE` says.
fn keeps_above(x: &X, id: u32) -> bool {
    match x.above.lock().ok().and_then(|above| above.get(&id).copied()) {
        Some(asked) => asked,
        None => has_state(x, id, x.atoms._NET_WM_STATE_ABOVE),
    }
}

/// Whether the window has `state` in its `_NET_WM_STATE`.
fn has_state(x: &X, id: u32, state: u32) -> bool {
    x.conn
        .get_property(false, id, x.atoms._NET_WM_STATE, AtomEnum::ATOM, 0, 64)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.value32().is_some_and(|mut v| v.any(|s| s == state)))
}

/// Whether the window manager has the window maximized now (both `_NET_WM_STATE_MAXIMIZED_VERT` and `_HORZ` in its
/// `_NET_WM_STATE`, as GPUI reads them), read from the server rather than from the state GPUI last saw. `None` when it
/// isn't an X window.
pub fn is_maximized(window: &Window) -> Option<bool> {
    let (x, id) = target(window)?;
    let reply = x.conn.get_property(false, id, x.atoms._NET_WM_STATE, AtomEnum::ATOM, 0, 64).ok()?.reply().ok()?;
    let states: Vec<u32> = reply.value32().map(|v| v.collect()).unwrap_or_default();
    Some(states.contains(&x.atoms._NET_WM_STATE_MAXIMIZED_VERT) && states.contains(&x.atoms._NET_WM_STATE_MAXIMIZED_HORZ))
}

/// The windows about to open that show only one pixel until [`set_shown_region`] says what they show
/// ([`note_unshown`]), by the bounds they are opened with: the pixel (logical pixels in the window) and when it was noted.
#[allow(clippy::type_complexity)]
static UNSHOWN: Mutex<Vec<(Bounds<Pixels>, gpui::Point<Pixels>, Instant)>> = Mutex::new(Vec::new());

/// Notes that the window about to open with `bounds` shows only the pixel at `at` (logical pixels in the window) until
/// [`set_shown_region`] gives it a region ([`hide_before_map`]). A note that no window took within 10 s is dropped.
pub(crate) fn note_unshown(bounds: Bounds<Pixels>, at: gpui::Point<Pixels>) {
    if !x11_session() {
        return;
    }
    if let Ok(mut unshown) = UNSHOWN.lock() {
        unshown.retain(|(_, _, noted)| noted.elapsed() < Duration::from_secs(10));
        unshown.push((bounds, at, Instant::now()));
        if unshown.len() > 16 {
            unshown.remove(0);
        }
    }
}

/// Cuts a window GPUI has just made, and not mapped yet, down to the one pixel noted for it ([`note_unshown`]), so it
/// shows next to nothing between its map and its first [`set_shown_region`]: without a compositing manager its
/// transparent pixels would show black for that frame. Not to nothing: a window with nothing to show gets no exposure,
/// and GPUI never draws it. With a compositing manager the window stays whole ([`set_shown_region`]).
pub(crate) fn hide_before_map(window: &dyn gpui::PlatformWindow, bounds: Bounds<Pixels>) {
    let noted = UNSHOWN.lock().ok().and_then(|mut unshown| {
        let at = unshown.iter().rposition(|(b, _, noted)| *b == bounds && noted.elapsed() < Duration::from_secs(10))?;
        Some(unshown.remove(at))
    });
    let Some((_, at, _)) = noted else { return };
    let Some(id) = window_id(window) else { return };
    let Some(x) = x() else { return };
    if composited(x) {
        return;
    }
    let scale = window.scale_factor();
    // On the part of the window that is on the screen, as the server has placed it (GPUI's popup can sit off the place
    // asked for): a pixel cut away or off the screen gets no exposure either, and the pointer can be on a panel outside
    // the work area.
    let (left, top) = ((f32::from(at.x) * scale) as i32, (f32::from(at.y) * scale) as i32);
    let geometry = |w: u32| x.conn.get_geometry(w).ok().and_then(|c| c.reply().ok());
    let (left, top) = match (geometry(id), geometry(x.root)) {
        (Some(g), Some(root)) => (on_screen(left, g.x, g.width, root.width), on_screen(top, g.y, g.height, root.height)),
        _ => {
            let size = |extent: Pixels| (f32::from(extent) * scale) as i32;
            (left.clamp(0, (size(bounds.size.width) - 1).max(0)), top.clamp(0, (size(bounds.size.height) - 1).max(0)))
        }
    };
    let pixel = Rectangle { x: clamp_i16(left), y: clamp_i16(top), width: 1, height: 1 };
    let set = x.conn.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, id, 0, 0, &[pixel]).is_ok();
    if !set || !sync(x) {
        log::warn!("hiding X window {id:#x} before its map failed");
    }
}

/// `v`, a coordinate in a window at `origin` with `size` (pixels on one axis), moved onto the part of the window that is
/// on a screen of `screen` pixels; onto the window when none of it is.
fn on_screen(v: i32, origin: i16, size: u16, screen: u16) -> i32 {
    let window_end = i32::from(size) - 1;
    let (low, high) = ((-i32::from(origin)).max(0), (i32::from(screen) - i32::from(origin)).min(i32::from(size)) - 1);
    if low <= high { v.clamp(low, high) } else { v.clamp(0, window_end.max(0)) }
}

/// Whether a compositing manager runs on the screen (`_NET_WM_CM_Sn` has an owner): without one, an ARGB window's
/// transparent pixels show black, as no one blends them.
fn composited(x: &X) -> bool {
    x.conn.get_selection_owner(x.compositor).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.owner != x11rb::NONE)
}

/// Cuts the window to `panels` (x, y, width, height in device pixels from the window's top left, and each one's corner
/// radius in device pixels): it takes the pointer only over them, the rest of the screen getting its own clicks (#1410).
/// Without a compositing manager its bounding shape is cut, with their corners cut round ([`rounded_rect`]), so it also
/// shows only them, as its transparent pixels would show black (#1411). With one only its input shape is cut, square:
/// the compositor blends the rest, and picom 12 left the windows under a window with a bounding shape black until they
/// were damaged again (i3, 4 Dec 2026), while an input shape changes nothing it draws. Returns whether the window is an
/// X window.
pub fn set_shown_region(window: &Window, panels: &[(Rect, f32)]) -> bool {
    let Some((x, id)) = target(window) else { return false };
    let (kind, rects): (SK, Vec<Rect>) = if composited(x) {
        (SK::INPUT, panels.iter().map(|&(rect, _)| rect).collect())
    } else {
        (SK::BOUNDING, panels.iter().flat_map(|&(rect, radius)| rounded_rect(rect, radius)).collect())
    };
    let rects: Vec<Rectangle> = rects
        .into_iter()
        .filter(|r| r.2 > 0 && r.3 > 0)
        .map(|(rx, ry, w, h)| Rectangle { x: clamp_i16(rx), y: clamp_i16(ry), width: w.clamp(0, i32::from(u16::MAX)) as u16, height: h.clamp(0, i32::from(u16::MAX)) as u16 })
        .collect();
    let sent = x.conn.shape_rectangles(SO::SET, kind, ClipOrdering::UNSORTED, id, 0, 0, &rects).is_ok();
    if !sent || x.conn.flush().is_err() {
        log::warn!("shaping X window {id:#x} failed");
    }
    true
}

fn clamp_i16(v: i32) -> i16 {
    v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// The pixels of the rectangle `rect` with its corners rounded at `radius` (device pixels) as rectangles: the pixels
/// whose centres lie inside the rounded rectangle, a band of rows for each run of rows that starts at the same column.
pub(crate) fn rounded_rect(rect: Rect, radius: f32) -> Vec<Rect> {
    let (x, y, w, h) = rect;
    let r = radius.min(w as f32 / 2.0).min(h as f32 / 2.0);
    if r < 1.0 || w <= 0 || h <= 0 {
        return vec![rect];
    }
    // The first column in of row `row` from the nearer edge (top or bottom).
    let inset = |row: i32| -> i32 {
        let dy = r - (row as f32 + 0.5);
        if dy <= 0.0 {
            return 0;
        }
        let dx = r - (r * r - dy * dy).max(0.0).sqrt();
        // A pixel is in when its centre (column + 0.5) is at least `dx` in.
        (dx - 0.5).ceil().max(0.0) as i32
    };
    let corner_rows = (r.ceil() as i32).min(h / 2);
    let mut top: Vec<Rect> = Vec::new();
    let mut row = 0;
    while row < corner_rows {
        let i = inset(row);
        let start = row;
        while row < corner_rows && inset(row) == i {
            row += 1;
        }
        if w - 2 * i > 0 {
            top.push((x + i, y + start, w - 2 * i, row - start));
        }
    }
    let mut rects = top.clone();
    if h - 2 * corner_rows > 0 {
        rects.push((x, y + corner_rows, w, h - 2 * corner_rows));
    }
    // The bottom corners mirror the top ones.
    rects.extend(top.iter().rev().map(|&(rx, ry, rw, rh)| (rx, y + h - (ry - y) - rh, rw, rh)));
    rects
}

/// The X window id of `window`, for [`pointer_over`]. `None` when it isn't an X window.
pub fn hit_id(window: &Window) -> Option<u32> {
    window_id(window)
}

/// Whether the pointer is over what the X window `id` takes the pointer on, by the X server's own hit test, which
/// follows its bounding and input shapes and its place on the screen. `None` without an X connection.
pub fn pointer_over(id: u32) -> Option<bool> {
    let x = x()?;
    let reply = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    Some(reply.child == id)
}

/// Whether a mouse button (left, middle or right) is down, as the X server has it now, on X11.
pub fn mouse_button_down() -> Option<bool> {
    if !x11_session() {
        return None;
    }
    let x = x()?;
    let reply = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    Some(reply.mask.intersects(KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3))
}

/// Whether Shift is down, as the X server has it now, on X11.
pub fn shift_down() -> Option<bool> {
    if !x11_session() {
        return None;
    }
    let x = x()?;
    let reply = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    Some(reply.mask.contains(KeyButMask::SHIFT))
}

/// Keeps the window above the others (`_NET_WM_STATE_ABOVE`) or not. A window opened right after as its own
/// ([`set_owner`]) takes that layer from what was asked here, not from the window's state, which the window manager
/// changes after this returns (i3 never does): the Actions toolbar's editor opens as the bar leaves the top (#1413).
/// An override-redirect window (GPUI's `PopUp`) is left alone: no window manager stacks it or lists it, it is already
/// above the managed windows and off the taskbar, and no [`window_closed`] would forget it. Returns whether the window is
/// an X window.
pub fn set_topmost(window: &Window, topmost: bool) -> bool {
    let Some((x, id)) = target(window) else { return false };
    if override_redirect(x, id) {
        return true;
    }
    if let Ok(mut above) = x.above.lock() {
        above.insert(id, topmost);
    }
    if !change_state(x, id, topmost, [x.atoms._NET_WM_STATE_ABOVE, 0]) {
        log::warn!("keeping X window {id:#x} on top failed");
    }
    true
}

/// Takes the window manager's frame away (`_MOTIF_WM_HINTS` with no decorations, which GPUI only asks for when a
/// compositor draws shadows) and keeps the window off the taskbar and the pager; [`set_window_rect`] then gives it a
/// fixed size. Returns whether the window is an X window.
pub fn make_frameless(window: &Window) -> bool {
    let Some((x, id)) = target(window) else { return false };
    if let Ok(mut frameless) = x.frameless.lock() {
        frameless.insert(id);
    }
    // GPUI maps a window before the app sees it, so a window manager may already have taken it in with GPUI's hints; one
    // that reads them only then (a tiling one) takes it in again once `set_window_rect` has fixed its size (`retake`).
    let managed = x.conn.get_property(false, id, x.atoms.WM_STATE, x.atoms.WM_STATE, 0, 2).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.value_len > 0);
    log::debug!("making X window {id:#x} frameless, already managed: {managed}");
    let framed = if is_fixed(x, id) {
        // No decorations, and the functions of a window that can't be resized, as Avalonia gives a window without
        // system decorations.
        write_motif_hints(x, id, false)
    } else {
        // flags: MWM_HINTS_DECORATIONS; functions, decorations (none), input mode, status.
        let hints = [2u32, 0, 0, 0, 0];
        x.conn.change_property32(PropMode::REPLACE, id, x.atoms._MOTIF_WM_HINTS, x.atoms._MOTIF_WM_HINTS, &hints).is_ok()
    };
    let listed = change_state(x, id, true, [x.atoms._NET_WM_STATE_SKIP_TASKBAR, x.atoms._NET_WM_STATE_SKIP_PAGER]);
    if !framed || !listed {
        log::warn!("making X window {id:#x} frameless failed");
    }
    true
}

/// The window as an owner: its X window.
pub fn owner(window: &Window) -> Option<u32> {
    target(window).map(|(_, id)| id)
}

/// Makes `window` belong to `owner` (`WM_TRANSIENT_FOR`), so the window manager keeps it above its owner; an owner
/// kept above the others puts it in that layer too, as on Windows. An owner that isn't on screen (minimized, which is
/// how ShareX hides a window on Linux) is left out: window managers minimize a window with its owner, and would hide it.
/// A `modeless` one (`Show(owner)`) is remembered, so it can be taken off its owner while ShareX hides the owner and
/// put back afterwards ([`release_modeless_dialogs`], [`restore_modeless_dialogs`]); one left out now goes on its
/// owner once the owner is back.
pub fn set_owner(window: &Window, owner: u32, modeless: bool) {
    let Some((x, id)) = target(window) else { return };
    let shown = viewable(x, owner);
    if let Ok(mut dialogs) = x.modeless.lock() {
        // A new window: any entry under its id is a closed window's.
        dialogs.forget(id);
        if modeless {
            dialogs.add(id, owner, !shown);
        }
    }
    if !shown {
        return;
    }
    let _ = x.conn.change_property32(PropMode::REPLACE, id, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[owner]);
    if keeps_above(x, owner) {
        change_state(x, id, true, [x.atoms._NET_WM_STATE_ABOVE, 0]);
    }
    let _ = x.conn.flush();
}

/// Whether the X window still exists.
fn exists(x: &X, id: u32) -> bool {
    x.conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()).is_some()
}

/// Takes the modeless dialogs of `window` ([`set_owner`]) off it (`WM_TRANSIENT_FOR`) before ShareX minimizes it, which
/// is how ShareX hides a window on Linux: openbox, xfwm4 and metacity iconify a transient window with its owner, so the
/// icon pack prompt went into the taskbar with the main window, and Avalonia's `Hide` (an unmap, which leaves it shown)
/// and Windows keep it on screen (#1618). The server has the change before this returns, so a window manager reads it
/// before GPUI's minimize. An owner not on screen keeps them: it took them along already. Returns whether the window is
/// an X window.
pub fn release_modeless_dialogs(window: &Window) -> bool {
    let Some((x, id)) = target(window) else { return false };
    if !x.modeless.lock().is_ok_and(|d| d.has(id, false)) || !viewable(x, id) {
        return true;
    }
    let Ok(mut dialogs) = x.modeless.lock() else { return true };
    dialogs.prune(|w| exists(x, w));
    let released = dialogs.release(id);
    drop(dialogs);
    if released.is_empty() {
        return true;
    }
    for dialog in &released {
        let _ = x.conn.delete_property(*dialog, AtomEnum::WM_TRANSIENT_FOR.into());
    }
    if !sync(x) {
        log::warn!("taking the dialogs {released:#x?} off X window {id:#x} failed");
    }
    log::debug!("dialogs {released:#x?} taken off X window {id:#x} while it is hidden");
    true
}

/// Puts the dialogs [`release_modeless_dialogs`] took off `window` back on it (`WM_TRANSIENT_FOR`) once it is on screen
/// again, and brings each in front of it, where the owner's activation put the owner. Call it when the window is active
/// again, however it came back (ShareX showing it, or the taskbar). Nothing happens while it isn't on screen, and a
/// dialog the user minimized meanwhile stays off it until a later call finds it shown.
/// Returns whether the window is an X window.
pub fn restore_modeless_dialogs(window: &Window) -> bool {
    let Some((x, id)) = target(window) else { return false };
    // Each activation of the main window comes here: nothing is asked of the X server unless a dialog is off it.
    if !x.modeless.lock().is_ok_and(|d| d.has(id, true)) || !viewable(x, id) {
        return true;
    }
    let Ok(mut dialogs) = x.modeless.lock() else { return true };
    dialogs.prune(|w| exists(x, w));
    let restored = dialogs.restore(id, |dialog| viewable(x, dialog));
    drop(dialogs);
    if restored.is_empty() {
        return true;
    }
    let above = keeps_above(x, id);
    for &dialog in &restored {
        let _ = x.conn.change_property32(PropMode::REPLACE, dialog, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[id]);
        if above {
            change_state(x, dialog, true, [x.atoms._NET_WM_STATE_ABOVE, 0]);
        }
        // A restack request, which the window manager gets (the window is in its frame) and applies to the frame.
        let _ = x.conn.configure_window(dialog, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
    }
    if x.conn.flush().is_err() {
        log::warn!("putting the dialogs {restored:#x?} back on X window {id:#x} failed");
    }
    log::debug!("dialogs {restored:#x?} back on X window {id:#x}");
    true
}

/// Gives an override-redirect window (GPUI's `PopUp`: the full-screen overlays) the keyboard focus (`SetInputFocus`)
/// and returns the window that had it, for [`give_back_keyboard_focus`]. No window manager focuses such a window, and
/// GPUI's X11 backend leaves `WindowOptions.focus` and `activate_window` to the window manager (`_NET_ACTIVE_WINDOW`), so
/// without this the overlay's keys (Escape) go to the window that had the focus. GPUI maps the window on its own
/// connection, so this waits up to 100 ms for it to be viewable. `None` when it isn't an X window or can't be focused.
pub fn take_keyboard_focus(window: &Window) -> Option<u32> {
    let (x, id) = target(window)?;
    let previous = x.conn.get_input_focus().ok()?.reply().ok()?.focus;
    let until = Instant::now() + Duration::from_millis(100);
    while !viewable(x, id) {
        if Instant::now() >= until {
            log::warn!("X window {id:#x} isn't viewable, so it can't take the keyboard");
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    // When the overlay goes before the focus is given back, the server gives it to the overlay's parent, the root.
    let set = x.conn.set_input_focus(InputFocus::PARENT, id, x11rb::CURRENT_TIME).ok()?.check();
    if let Err(e) = set {
        log::warn!("giving X window {id:#x} the keyboard failed: {e}");
        return None;
    }
    log::debug!("X window {id:#x} took the keyboard from {previous:#x}");
    Some(previous)
}

/// Gives the keyboard focus back to `previous`, the window that had it before [`take_keyboard_focus`], as Windows
/// activates the window under a closed one, when the focus is still on `window` (or fell back to the root as `window`
/// went) and `previous` is still on screen. `PointerRoot` and `None` are given back as they were.
pub fn give_back_keyboard_focus(window: u32, previous: u32) {
    let Some(x) = x() else { return };
    let Some(now) = x.conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map(|r| r.focus) else { return };
    if !gives_keyboard_back(now, window, x.root, previous) || (!focus_value(previous) && !viewable(x, previous)) {
        return;
    }
    if x.conn.set_input_focus(InputFocus::PARENT, previous, x11rb::CURRENT_TIME).is_err() || x.conn.flush().is_err() {
        log::warn!("giving the keyboard back to X window {previous:#x} failed");
    }
}

/// `None` (0) or `PointerRoot` (1): a focus that names no window.
fn focus_value(w: u32) -> bool {
    w == u32::from(InputFocus::NONE) || w == u32::from(InputFocus::POINTER_ROOT)
}

/// Whether the keyboard goes back to `previous` when the focus is `now`: only while it is still the overlay's
/// (`window`), or fell to the root or to no window as the overlay went; a window the user (or the window manager) gave
/// it to since keeps it.
fn gives_keyboard_back(now: u32, window: u32, root: u32, previous: u32) -> bool {
    now != previous && (now == window || now == root || focus_value(now))
}

/// The pointer's position in desktop pixels, on an X11 session. Not under Xwayland in a Wayland session, even without
/// `WAYLAND_DISPLAY`: Xwayland knows the pointer only while it is over an X window (#1447). [`pointer`] still answers
/// there, for a drag of ShareX's own window, which the pointer is over.
pub fn pointer_position() -> Option<(i32, i32)> {
    if wayland_session_type(std::env::var_os("XDG_SESSION_TYPE").as_deref()) {
        return None;
    }
    pointer().map(|(at, _)| at)
}

/// Whether `XDG_SESSION_TYPE` says the session is Wayland.
fn wayland_session_type(session_type: Option<&std::ffi::OsStr>) -> bool {
    session_type.is_some_and(|t| t.eq_ignore_ascii_case("wayland"))
}

/// The pointer's position in desktop pixels and whether the left button is down, as the X server has them now.
pub fn pointer() -> Option<((i32, i32), bool)> {
    if !x11_session() {
        return None;
    }
    let x = x()?;
    let reply = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    Some(((reply.root_x as i32, reply.root_y as i32), reply.mask.contains(KeyButMask::BUTTON1)))
}

/// Moves the window's frame to `(x, y)` (desktop pixels) without changing its hints or size and without waiting for the
/// window manager, for the steps of a drag, which may come faster than it follows. Returns whether the window is an X
/// window.
pub fn move_window(window: &Window, (left, top): (i32, i32)) -> bool {
    let Some((x, id)) = target(window) else { return false };
    // With `NorthWest` gravity the frame's top left goes where the client asks to be (ICCCM 4.1.2.3).
    if x.conn.configure_window(id, &ConfigureWindowAux::new().x(left).y(top)).is_err() || x.conn.flush().is_err() {
        log::warn!("moving X window {id:#x} failed");
    }
    true
}

/// The desktop's work area (`_NET_WORKAREA` of the current desktop): the screen without the panels the window manager
/// keeps windows off. One rectangle over every monitor.
pub fn work_area() -> Option<Rect> {
    if !x11_session() {
        return None;
    }
    let x = x()?;
    let desktop = x
        .conn
        .get_property(false, x.root, x.atoms._NET_CURRENT_DESKTOP, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut v| v.next()))
        .unwrap_or(0) as usize;
    desktop_work_area(x, desktop)
}

/// `_NET_WORKAREA` of the desktop `desktop`, else of the first one.
fn desktop_work_area(x: &X, desktop: usize) -> Option<Rect> {
    let reply = x.conn.get_property(false, x.root, x.atoms._NET_WORKAREA, AtomEnum::CARDINAL, 0, 4096).ok()?.reply().ok()?;
    let areas: Vec<u32> = reply.value32()?.collect();
    let (areas, _) = areas.as_chunks::<4>();
    let area = areas.get(desktop).or_else(|| areas.first())?;
    Some((area[0] as i32, area[1] as i32, area[2] as i32, area[3] as i32))
}

/// Puts an override-redirect window (GPUI's popups) exactly over `rect` (desktop pixels). No window manager places one,
/// GPUI opens it 2 pixels right of where it was asked, and its size is its logical size at GPUI's scale, which can miss
/// a monitor's by a pixel at a fractional scale. Returns whether the window is an X window.
pub fn place_override_redirect(window: &Window, (left, top, width, height): Rect) -> bool {
    let Some((x, id)) = target(window) else { return false };
    let aux = ConfigureWindowAux::new().x(left).y(top).width(width.max(1) as u32).height(height.max(1) as u32);
    if x.conn.configure_window(id, &aux).is_err() || x.conn.flush().is_err() {
        log::warn!("placing X window {id:#x} failed");
    }
    true
}

/// The desktop pixel at the top left corner of a window's client area, as the X server has it now.
pub fn window_origin(window: &Window) -> Option<(i32, i32)> {
    let (x, id) = target(window)?;
    let r = x.conn.translate_coordinates(id, x.root, 0, 0).ok()?.reply().ok()?;
    Some((r.dst_x as i32, r.dst_y as i32))
}

/// Whether a compositing manager owns the screen's `_NET_WM_CM_S<n>` selection (EWMH "Compositing Managers").
/// Without one, the X server draws a window's transparent pixels opaque. `None` when the X server can't be reached.
pub fn compositing() -> Option<bool> {
    Some(composited(x()?))
}

/// Whether the window is an X window: the window manager decides where a new one goes.
pub fn is_x11(window: &Window) -> bool {
    window_id(window).is_some()
}

#[cfg(test)]
mod modeless_tests {
    use super::ModelessDialogs;

    #[test]
    fn a_hidden_owner_releases_only_its_own_dialogs_once_and_gets_them_back() {
        let mut d = ModelessDialogs::default();
        d.add(10, 1, false);
        d.add(11, 2, false);
        assert!(d.has(1, false) && !d.has(1, true));
        assert_eq!(d.release(1), vec![10]);
        assert!(d.has(1, true) && !d.has(1, false) && !d.has(3, true));
        // Hidden again (the capture hide while it is in the tray): nothing more to take off.
        assert!(d.release(1).is_empty());
        assert_eq!(d.restore(1, |_| true), vec![10]);
        assert!(d.restore(1, |_| true).is_empty());
        assert_eq!(d.release(2), vec![11]);
    }

    #[test]
    fn a_dialog_opened_over_a_hidden_owner_goes_on_it_when_it_is_back() {
        let mut d = ModelessDialogs::default();
        d.add(10, 1, true);
        assert!(d.release(1).is_empty());
        assert_eq!(d.restore(1, |_| true), vec![10]);
    }

    #[test]
    fn a_dialog_minimized_meanwhile_stays_off_until_it_is_shown() {
        let mut d = ModelessDialogs::default();
        d.add(10, 1, false);
        d.release(1);
        assert!(d.restore(1, |_| false).is_empty());
        assert!(d.has(1, true));
        assert_eq!(d.restore(1, |_| true), vec![10]);
    }

    #[test]
    fn a_closed_window_is_forgotten_as_dialog_and_as_owner() {
        let mut d = ModelessDialogs::default();
        d.add(10, 1, false);
        d.add(11, 1, false);
        d.add(12, 2, false);
        d.forget(10);
        d.forget(2);
        assert_eq!(d.release(1), vec![11]);
        assert!(d.release(2).is_empty() && !d.has(2, true));
    }

    #[test]
    fn closed_dialogs_and_gone_owners_are_forgotten() {
        let mut d = ModelessDialogs::default();
        d.add(10, 1, false);
        d.add(11, 2, false);
        d.add(12, 3, false);
        d.add(10, 1, false);
        assert_eq!(d.0.len(), 3);
        d.prune(|w| w != 11 && w != 3);
        assert_eq!(d.release(1), vec![10]);
        assert!(d.release(2).is_empty());
        assert!(d.release(3).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_states_adds_each_state_once_and_takes_states_off() {
        // As `ChangeWMAtoms` before the map: the window's other states stay, a state already there isn't repeated.
        assert_eq!(changed_states(vec![], true, [7, 0]), [7]);
        assert_eq!(changed_states(vec![3, 7], true, [7, 0]), [3, 7]);
        assert_eq!(changed_states(vec![3], true, [7, 8]), [3, 7, 8]);
        assert_eq!(changed_states(vec![3], true, [7, 7]), [3, 7]);
        assert_eq!(changed_states(vec![3, 7, 8], false, [7, 0]), [3, 8]);
        assert_eq!(changed_states(vec![3], false, [7, 8]), [3]);
        assert_eq!(changed_states(vec![3, 7, 8], false, [7, 8]), [3]);
        assert_eq!(changed_states(vec![3], true, [0, 0]), [3]);
    }

    #[test]
    fn net_wm_icon_lists_each_size_then_its_argb_pixels() {
        let small = image::RgbaImage::from_pixel(1, 1, image::Rgba([0x11, 0x22, 0x33, 0x44]));
        let big = image::RgbaImage::from_pixel(2, 1, image::Rgba([0xff, 0, 0, 0x80]));
        assert_eq!(net_wm_icon(&[small, big]), [1, 1, 0x4411_2233, 2, 1, 0x80ff_0000, 0x80ff_0000]);
    }

    #[test]
    fn the_keyboard_goes_back_only_while_the_overlay_or_nobody_has_it() {
        let (overlay, root, xterm, other) = (0x40_0027, 0x1e3, 0xe0_000c, 0xa0_0001);
        // Still on the overlay, or fallen to the root, PointerRoot or None as it went.
        for now in [overlay, root, 1, 0] {
            assert!(gives_keyboard_back(now, overlay, root, xterm), "{now:#x}");
        }
        // Someone else took it since, or it is already back.
        assert!(!gives_keyboard_back(other, overlay, root, xterm));
        assert!(!gives_keyboard_back(xterm, overlay, root, xterm));
        // A PointerRoot focus from before is given back as it was.
        assert!(gives_keyboard_back(overlay, overlay, root, 1));
        assert!(!gives_keyboard_back(1, overlay, root, 1));
    }

    #[test]
    fn a_maximum_size_never_goes_below_the_minimum() {
        assert_eq!(max_size_hint(Some((384, 120)), (1000, 120)), (1000, 120));
        assert_eq!(max_size_hint(Some((480, 150)), (1250, 150)), (1250, 150));
        assert_eq!(max_size_hint(Some((500, 200)), (400, 120)), (500, 200));
        assert_eq!(max_size_hint(None, (1000, 120)), (1000, 120));
    }

    #[test]
    fn a_fixed_size_is_min_equal_to_max_in_steps_of_a_pixel() {
        // GPUI's own hints: no minimum, the GPU's texture size as the maximum.
        let gpui = WmSizeHints { max_size: Some((16384, 16384)), ..WmSizeHints::default() };
        let fixed = fixed_size_hints(gpui, (424, 324));
        assert_eq!((fixed.min_size, fixed.max_size, fixed.size_increment), (Some((424, 324)), Some((424, 324)), Some((1, 1))));
        // The place and size asked for before the map (`PPosition`, `PSize`) stay, and a new size replaces the old.
        let placed = WmSizeHints {
            position: Some((WmSizeHintsSpecification::ProgramSpecified, 748, 378)),
            size: Some((WmSizeHintsSpecification::ProgramSpecified, 424, 324)),
            ..fixed
        };
        let grown = fixed_size_hints(placed, (424, 360));
        assert_eq!((grown.min_size, grown.max_size), (Some((424, 360)), Some((424, 360))));
        assert!(matches!(grown.position, Some((WmSizeHintsSpecification::ProgramSpecified, 748, 378))));
        assert!(matches!(grown.size, Some((WmSizeHintsSpecification::ProgramSpecified, 424, 324))));
        assert!(grown.base_size.is_none() && grown.aspect.is_none() && grown.win_gravity.is_none());
    }

    #[test]
    fn a_fixed_size_window_has_avalonias_motif_hints() {
        // Avalonia 12.2 with `CanResize="False"`: move, minimize and close; border, title, menu and minimize.
        assert_eq!(fixed_motif_hints(true, true), [3, 4 | 8 | 32, 2 | 8 | 16 | 32, 0, 0]);
        // `CanMinimize="False"` takes the minimize function and button away too.
        assert_eq!(fixed_motif_hints(true, false), [3, 4 | 32, 2 | 8 | 16, 0, 0]);
        // No frame (`SystemDecorations="None"`, or a window that draws its own): the same functions, no decorations.
        assert_eq!(fixed_motif_hints(false, true), [3, 4 | 8 | 32, 0, 0, 0]);
        assert_eq!(fixed_motif_hints(false, false), [3, 4 | 32, 0, 0, 0]);
    }

    #[test]
    fn a_window_with_its_own_frame_has_avalonias_motif_hints() {
        // Avalonia 12.2 with `ExtendClientAreaToDecorationsHint` and `WindowDecorations="BorderOnly"` (the C# Photo
        // editor under openbox, 5 Dec 2026): `_MOTIF_WM_HINTS` 0x3, 0x3e, 0x0, 0x0, 0x0.
        assert_eq!(OWN_FRAME_MOTIF_HINTS, [0x3, 0x3e, 0, 0, 0]);
    }

    #[test]
    fn the_first_pixel_lands_on_the_screen_part_of_the_window() {
        // A work-area window 1920 wide placed 2 pixels right on a 1920 screen: the last 2 columns are off it.
        assert_eq!(on_screen(1919, 2, 1920, 1920), 1917);
        assert_eq!(on_screen(500, 2, 1920, 1920), 500);
        // Past its own size (the pointer on a panel below the work area) and left of the screen.
        assert_eq!(on_screen(1060, 0, 1040, 1080), 1039);
        assert_eq!(on_screen(0, -10, 100, 1920), 10);
        // Off the screen entirely: inside the window at least.
        assert_eq!(on_screen(150, 2000, 100, 1920), 99);
    }

    #[test]
    fn a_rounded_rect_keeps_the_pixels_inside_its_corners() {
        // No radius, or under a pixel: the rectangle itself.
        assert_eq!(rounded_rect((10, 20, 30, 40), 0.0), vec![(10, 20, 30, 40)]);
        assert_eq!(rounded_rect((10, 20, 30, 40), 0.5), vec![(10, 20, 30, 40)]);
        // A 4 px radius: rows 0..4 start 2, 1, 0, 0 columns in (pixel centres inside the circle), then the middle band,
        // then the same rows mirrored at the bottom.
        let rects = rounded_rect((0, 0, 20, 10), 4.0);
        assert_eq!(rects, vec![(2, 0, 16, 1), (1, 1, 18, 1), (0, 2, 20, 2), (0, 4, 20, 2), (0, 6, 20, 2), (1, 8, 18, 1), (2, 9, 16, 1)]);
        // Every pixel of every row is covered once.
        let area: i32 = rects.iter().map(|r| r.2 * r.3).sum();
        assert_eq!(area, 200 - 4 * 3);
        // A radius larger than half the rectangle is held to it.
        let small = rounded_rect((5, 5, 6, 6), 8.0);
        assert!(small.iter().all(|&(x, y, w, h)| x >= 5 && y >= 5 && x + w <= 11 && y + h <= 11));
        assert_eq!(small.iter().map(|r| r.3).sum::<i32>(), 6);
    }

    #[test]
    fn wm_state_withdrawn_means_no_window_manager_has_it() {
        assert!(!wm_has_window(None));
        assert!(!wm_has_window(Some(0)));
        assert!(wm_has_window(Some(1)));
        assert!(wm_has_window(Some(3)));
    }

    #[test]
    fn a_window_both_placed_and_maximized_has_one_note() {
        use gpui::{point, px, size};
        let now = Instant::now();
        let a = Bounds::new(point(px(100.0), px(50.0)), size(px(1500.0), px(920.0)));
        let b = Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0)));
        let place = |p: &mut Vec<Pending>, bounds, startup| add_note(p, bounds, now, |n| n.startup.is_none(), |n| n.startup = Some(startup));
        let maximize = |p: &mut Vec<Pending>, bounds| add_note(p, bounds, now, |n| !n.maximized, |n| n.maximized = true);
        // Placed, then maximized (the Photo editor), or the other way round: one note with both.
        let mut pending = Vec::new();
        place(&mut pending, a, Startup::Manual((100, 50)));
        maximize(&mut pending, a);
        maximize(&mut pending, b);
        place(&mut pending, b, Startup::CenterScreen);
        assert_eq!(pending.len(), 2);
        assert_eq!((pending[0].startup, pending[0].maximized), (Some(Startup::Manual((100, 50))), true));
        assert_eq!((pending[1].startup, pending[1].maximized), (Some(Startup::CenterScreen), true));
        // A second window with the same bounds gets a note of its own, taken after the first.
        place(&mut pending, a, Startup::CenterScreen);
        assert_eq!(pending.len(), 3);
        assert_eq!((pending[2].startup, pending[2].maximized), (Some(Startup::CenterScreen), false));
        // Notes older than 10 s go.
        let later = now + Duration::from_secs(11);
        add_note(&mut pending, b, later, |n| !n.maximized, |n| n.maximized = true);
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].startup, pending[0].maximized), (None, true));
    }

    #[test]
    fn wayland_sessions_are_not_x11() {
        use std::ffi::OsStr;
        assert!(wayland_session_type(Some(OsStr::new("wayland"))));
        assert!(!wayland_session_type(Some(OsStr::new("x11"))));
        assert!(!wayland_session_type(None));
        assert!(is_x11_session(Some(OsStr::new(":0")), None));
        assert!(is_x11_session(Some(OsStr::new(":0")), Some(OsStr::new(""))));
        // XWayland's DISPLAY in a Wayland session: GPUI draws on Wayland, which places no windows for clients.
        assert!(!is_x11_session(Some(OsStr::new(":0")), Some(OsStr::new("wayland-0"))));
        assert!(!is_x11_session(None, None));
        assert!(!is_x11_session(Some(OsStr::new("")), None));
    }

    #[test]
    fn a_monitors_working_area_is_the_part_of_the_work_area_on_it() {
        // openbox's margins (40 px top, 25 px bottom) over two 1920x1080 monitors: one work area across both.
        let work = Some((0, 40, 3840, 1015));
        assert_eq!(working_area((0, 0, 1920, 1080), work), (0, 40, 1920, 1015));
        assert_eq!(working_area((1920, 0, 1920, 1080), work), (1920, 40, 1920, 1015));
        // A work area that misses the monitor, or none: the whole monitor.
        assert_eq!(working_area((3840, 0, 1280, 1024), work), (3840, 0, 1280, 1024));
        assert_eq!(working_area((0, 0, 1920, 1080), None), (0, 0, 1920, 1080));
    }

    #[test]
    fn the_frame_goes_around_the_client_area() {
        // openbox's default frame: 1 px sides and bottom, a 22 px title.
        let frame = (1, 1, 22, 1);
        assert_eq!(outer_rect((100, 200, 760, 560), frame), (99, 178, 762, 583));
        assert_eq!(client_request((99, 178, 762, 583), frame), (99, 178, 760, 560));
        // No frame (a frameless or override-redirect window): the same rectangle.
        assert_eq!(outer_rect((5, 6, 7, 8), (0, 0, 0, 0)), (5, 6, 7, 8));
        assert_eq!(client_request((5, 6, 7, 8), (0, 0, 0, 0)), (5, 6, 7, 8));
        // Never smaller than a pixel.
        assert_eq!(client_request((0, 0, 1, 1), frame), (0, 0, 1, 1));
    }

    #[test]
    fn a_client_put_where_its_frame_was_asked_to_go_is_moved_by_the_frame() {
        // i3's floating frame: 2 px sides and bottom, an 18 px title. Asked for the frame at 616,218, it put the client
        // there and the frame at 614,200 (#1184).
        let i3 = (2, 2, 18, 2);
        let asked = (616, 218, 764, 580);
        assert_eq!(client_placed_at_request(asked, (614, 200, 764, 580), i3), Some((2, 18)));
        // Where it was asked to go, or anywhere else (moved onto the screen, still on its way): nothing to correct.
        assert_eq!(client_placed_at_request(asked, asked, i3), None);
        assert_eq!(client_placed_at_request(asked, (600, 200, 764, 580), i3), None);
        assert_eq!(client_placed_at_request(asked, (614, 200, 760, 560), i3), None);
        // A window without a frame can't be off by one.
        assert_eq!(client_placed_at_request(asked, asked, (0, 0, 0, 0)), None);
    }
}
