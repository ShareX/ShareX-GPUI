//! Linux. The monitor list comes from xcap, which grabs the pixels too: through X11 on X11 sessions, and on Wayland
//! through screencopy or KWin's screencast. On Wayland the pixels are grabbed directly where the compositor allows it: the whole desktop
//! through [`wayland::ext_copy`] (ext-image-copy-capture, else wlr-screencopy, [`try_direct_wayland_desktop`]) and
//! chosen monitors through [`wayland::wlr_screencopy`] ([`direct_capture`]). KDE offers neither protocol, so there the
//! whole desktop comes from KWin's own interface, else from one portal screenshot ([`kde_capture`]). Other compositors
//! with neither protocol (GNOME) get one portal screenshot too, before xcap ([`portal_capture`]). The modules below
//! are the native backends of R002 P3's capability ladder, one file per rung. `sharex-session` plans the order for the running session (`sharex --diagnose` prints it), but this
//! crate doesn't read that plan yet: it tries the grabs in this order and falls back to xcap.
//!
//! [`geometry`] corrects where xcap puts the monitors.
//!
//! | Module | Rung | Sessions |
//! |---|---|---|
//! | [`x11`] | the cursor, the pointer and input; xcap grabs the pixels and lists the windows | X11 |
//! | [`wayland::ext_copy`] | `ext-image-copy-capture-v1` | any compositor that offers it |
//! | [`wayland::wlr_screencopy`] | `wlr-screencopy-unstable-v1` | Sway, Hyprland, river, labwc, Wayfire |
//! | [`wayland::hyprland_ipc`] | Hyprland's IPC socket, for the pointer position and the window list | Hyprland |
//! | [`wayland::sway_ipc`] | Sway's IPC socket, for the window list | Sway |
//! | [`wayland::kde_windows`] | a KWin script, for the window list and the active window | KDE Plasma 6 |
//! | [`wayland::kwin`] | `org.kde.KWin.ScreenShot2` | KDE Plasma, outside a sandbox, with a `.desktop` file for this program ([`wayland::kwin_entry`] writes one) |
//! | [`wayland::xdg_output`] | the registry check that keeps xcap's libwayshot from panicking | Wayland |
//! | [`wayland::portal`] | xdg-desktop-portal Screenshot, once for all monitors | KDE Plasma when KWin refuses; GNOME and other compositors with no direct grab |
//!
//! Rule: a module is named after a protocol or an interface, never after a distribution. A compositor gets its own
//! module only when it has an interface nobody else has, as KDE does.
//!
//! `wallpaper.rs` here, the desktop wallpaper for the editor's background, is declared in `sys/mod.rs` instead, so its
//! parsers are built and tested on every system.

pub(crate) mod process_name;
pub(crate) mod geometry;
pub(crate) mod wayland;
pub(crate) mod x11;

use crate::health::WindowListSource;
use crate::{DirectCapture, DirectDesktop, MonitorInfo, PixelRect, WindowInfo, WindowKind};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, mpsc};
use std::time::Duration;

/// Why xcap's monitor calls would panic in this session ([`wayland::xdg_output`]), or `None` when they are safe.
pub(crate) fn xcap_unsupported() -> Option<String> {
    wayland::xdg_output::xcap_unsupported()
}

/// [`wayland::xdg_output::fallback_monitors`]: `wl_output` monitor info when xcap would panic, `None` otherwise.
pub(crate) fn fallback_monitors() -> Option<anyhow::Result<Vec<MonitorInfo>>> {
    wayland::xdg_output::fallback_monitors()
}

/// [`wayland::xdg_output::mark_primary`].
pub(crate) fn mark_primary(monitors: &mut [MonitorInfo]) {
    wayland::xdg_output::mark_primary(monitors);
}

/// Replaces xcap's monitor geometry with the real one ([`geometry`]).
pub(crate) fn correct_monitors(monitors: &mut [MonitorInfo]) {
    if wayland::xdg_output::session_uses_wayland() {
        if let Some(outputs) = geometry::wayland_outputs() {
            geometry::apply_wayland(monitors, &outputs);
        }
    } else if let Some(x) = geometry::x_monitors() {
        geometry::apply_x11(monitors, &x);
    }
}

/// xcap's window rectangles as desktop pixels: in a Wayland session they are Xwayland's coordinates.
pub(crate) fn window_rects(rects: &mut [&mut PixelRect]) {
    if rects.is_empty() || !wayland::xdg_output::session_uses_wayland() {
        return;
    }
    let (Some(x), Ok(monitors)) = (geometry::x_monitors(), crate::monitors()) else { return };
    for rect in rects {
        **rect = geometry::from_xwayland(**rect, &x, &monitors);
    }
}

/// Single-connection direct Wayland enumeration + capture (`ext-image-copy-capture-v1` preferred,
/// `zwlr_screencopy_manager_v1` v3 fallback), with persistent SHM buffer reuse and parallel multi-output capture.
/// Returns `None` when the session is not Wayland, `SHAREX_CAPTURE_DIRECT=0`, or neither direct protocol succeeds,
/// allowing the caller to fall back to `list_monitors` + `libwayshot`/`xcap`.
pub(crate) fn try_direct_wayland_desktop(include_cursor: bool, want_bgra: bool) -> Option<DirectDesktop> {
    if !wayland_display() || std::env::var("SHAREX_CAPTURE_DIRECT").is_ok_and(|v| v == "0") {
        return None;
    }
    let pointer = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")
        .is_some()
        .then(|| std::thread::Builder::new().name("hyprland-cursorpos".into()).spawn(wayland::hyprland_ipc::cursor_position).ok())
        .flatten();
    let desktop = match wayland::ext_copy::capture_desktop(&DIRECT_DESKTOP_RUNNING, include_cursor, want_bgra, GRAB_DEADLINE) {
        Ok(d) => d,
        Err(e) => {
            log::debug!("direct Wayland capture (ext_copy/wlr) unavailable, falling back: {e:#}");
            return None;
        }
    };
    let raw_pointer = pointer.and_then(|h| h.join().ok()).flatten();
    Some(DirectDesktop {
        monitors: desktop.monitors,
        images: desktop.images,
        bgra: desktop.bgra,
        logical: desktop.logical,
        raw_pointer,
    })
}

/// Maps a Hyprland logical pointer position onto final post-gap-correction monitor bounds.
pub(crate) fn wayland_pointer_to_desktop(
    raw: Option<(f64, f64)>,
    logical: &[(f64, f64, f64, f64)],
    monitors: &[MonitorInfo],
) -> Option<(i32, i32)> {
    let p = raw?;
    let bounds: Vec<(i32, i32, u32, u32)> = monitors
        .iter()
        .map(|m| (m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height))
        .collect();
    wayland::hyprland_ipc::logical_to_desktop(p, logical, &bounds)
}

/// The monitors' pixels without xcap (wlr-screencopy), with the pointer read from Hyprland meanwhile. `None` when
/// this session cannot (not Wayland, no screencopy, the outputs do not fit xcap's monitors, or
/// `SHAREX_CAPTURE_DIRECT=0`), for the caller to capture through xcap. With `include_cursor` the compositor draws the
/// cursor into the frames (#1594).
pub(crate) fn direct_capture(monitors: &[MonitorInfo], include_cursor: bool) -> Option<DirectCapture> {
    match try_direct_capture(monitors, include_cursor, GRAB_DEADLINE) {
        Ok(direct) => Some(direct),
        Err(e) => {
            log::debug!("direct Wayland capture unavailable, using xcap: {e:#}");
            None
        }
    }
}

/// [`direct_capture`] for a session where xcap can't list the monitors (no X server, #1423), so there is no xcap to fall
/// back to: the same grab, with a longer deadline, and the reason it can't be done as the error.
pub(crate) fn direct_capture_required(monitors: &[MonitorInfo], include_cursor: bool) -> anyhow::Result<DirectCapture> {
    try_direct_capture(monitors, include_cursor, NO_XCAP_GRAB_DEADLINE)
        .map_err(|e| e.context("xcap can't list the monitors without an X server, and the compositor can't be captured directly either"))
}

fn try_direct_capture(monitors: &[MonitorInfo], include_cursor: bool, deadline: Duration) -> anyhow::Result<DirectCapture> {
    // The same test that chose the Wayland outputs as the monitors, so a session with only `WAYLAND_SOCKET` is not
    // told it is not a Wayland session.
    if !wayland_display() {
        anyhow::bail!("this is not a Wayland session (no WAYLAND_DISPLAY or WAYLAND_SOCKET)");
    }
    if std::env::var("SHAREX_CAPTURE_DIRECT").is_ok_and(|v| v == "0") {
        anyhow::bail!("direct capture is turned off by SHAREX_CAPTURE_DIRECT=0");
    }
    let pointer = std::thread::Builder::new().name("hyprland-cursorpos".into()).spawn(wayland::hyprland_ipc::cursor_position).ok();
    let owned = monitors.to_vec();
    let frames = match with_deadline(&GRAB_RUNNING, deadline, move || wayland::wlr_screencopy::capture(&owned, include_cursor)) {
        Deadline::Done(Ok(frames)) => frames,
        Deadline::Done(Err(e)) => return Err(e),
        Deadline::TimedOut => {
            log::warn!("direct Wayland capture took longer than {deadline:?}");
            anyhow::bail!("the compositor did not answer the screencopy request within {deadline:?}");
        }
        Deadline::Busy => {
            log::warn!("an earlier direct Wayland capture has not finished");
            anyhow::bail!("an earlier direct Wayland capture has not finished");
        }
    };
    // A frame within rounding of its bounds is what the desktop will hold; a lower-scale one is resized to them.
    let bounds: Vec<(i32, i32, u32, u32)> = monitors
        .iter()
        .zip(&frames.images)
        .map(|(m, i)| {
            let near = i.width().abs_diff(m.bounds.width) <= 2 && i.height().abs_diff(m.bounds.height) <= 2;
            let (w, h) = if near { i.dimensions() } else { (m.bounds.width, m.bounds.height) };
            (m.bounds.x, m.bounds.y, w, h)
        })
        .collect();
    let pointer = pointer.and_then(|h| h.join().ok()).flatten().and_then(|p| wayland::hyprland_ipc::logical_to_desktop(p, &frames.logical, &bounds));
    Ok(DirectCapture { images: frames.images, pointer })
}

/// Every monitor's pixels on KDE Wayland (#120), from one request for the whole desktop: KWin's ScreenShot2, else the
/// portal. xcap 0.11 has no screenshot portal, and its KWin screencast is restricted. `None` outside KDE Wayland or when
/// neither works, for the caller to capture through xcap; an error when the portal ends the capture ([`wayland::portal`]:
/// a refusal, or no answer in time), so the user is not asked again. `monitors` must be all of the session's monitors.
///
/// KWin draws the cursor only with `include_cursor`; the portal has no such option and always draws it.
/// `SHAREX_CAPTURE_DIRECT=0` skips KWin.
pub(crate) fn kde_capture(monitors: &[MonitorInfo], include_cursor: bool) -> anyhow::Result<Option<Vec<RgbaImage>>> {
    if !wayland_display() || !wayland::kwin::is_kde_session() {
        return Ok(None);
    }
    let direct = kde_direct();
    let images = first_kde_capture(
        || {
            anyhow::ensure!(direct, "direct capture is turned off by SHAREX_CAPTURE_DIRECT=0");
            anyhow::ensure!(!wayland::kwin_entry::pending(), "KDE has not read ShareX's desktop entry yet");
            wayland::kwin::capture_monitors(monitors, include_cursor)
        },
        || wayland::portal::capture_monitors(monitors),
    )?;
    let Some((images, from_portal)) = images else { return Ok(None) };
    if from_portal && !include_cursor {
        static CURSOR: Once = Once::new();
        CURSOR.call_once(|| log::warn!("the desktop portal always draws the cursor, so captures show it although Show cursor is off"));
    }
    Ok(Some(images))
}

fn kde_direct() -> bool {
    !std::env::var("SHAREX_CAPTURE_DIRECT").is_ok_and(|v| v == "0")
}

/// On KDE Wayland, writes the desktop entry KWin needs when no installed one covers this program, without waiting.
pub(crate) fn prepare_kde_capture() {
    if wayland_display() && wayland::kwin::is_kde_session() && kde_direct() && !ashpd::is_sandboxed() {
        wayland::kwin_entry::prepare();
    }
}

/// Removes what [`prepare_kde_capture`] wrote.
pub(crate) fn release_kde_capture() {
    wayland::kwin_entry::remove();
}

/// Every monitor's pixels from one portal screenshot, for the Wayland compositors other than KDE that have no direct
/// grab (GNOME), before xcap, whose Wayland capture has no screenshot portal. `None` outside Wayland, on KDE
/// ([`kde_capture`] has asked already) or when the request gets no picture, for the caller to capture through xcap. An
/// error ends the capture: the user said no, or the portal answered with a picture that can't be used, so xcap would
/// ask them again.
pub(crate) fn portal_capture(monitors: &[MonitorInfo]) -> anyhow::Result<Option<Vec<RgbaImage>>> {
    if !wayland_display() || wayland::kwin::is_kde_session() {
        return Ok(None);
    }
    one_portal_capture(wayland::portal::request_screenshot, |picture| wayland::portal::read_screenshot(picture, monitors))
}

fn one_portal_capture<T>(
    request: impl FnOnce() -> anyhow::Result<T>,
    read: impl FnOnce(T) -> anyhow::Result<Vec<RgbaImage>>,
) -> anyhow::Result<Option<Vec<RgbaImage>>> {
    match request() {
        Ok(uri) => {
            let images = read(uri)?;
            log::debug!("captured through one portal screenshot");
            Ok(Some(images))
        }
        Err(e) if wayland::portal::refused(&e) => Err(e),
        Err(e) => {
            log::warn!("no portal screenshot, using xcap: {e:#}");
            Ok(None)
        }
    }
}

/// The first of the two that works, and whether it was the portal.
fn first_kde_capture(
    kwin: impl FnOnce() -> anyhow::Result<Vec<RgbaImage>>,
    portal: impl FnOnce() -> anyhow::Result<Vec<RgbaImage>>,
) -> anyhow::Result<Option<(Vec<RgbaImage>, bool)>> {
    match kwin() {
        Ok(images) => {
            log::debug!("captured through KWin ScreenShot2");
            return Ok(Some((images, false)));
        }
        Err(e) => log::debug!("KWin ScreenShot2 unavailable, using the portal: {e:#}"),
    }
    match portal() {
        Ok(images) => {
            log::debug!("captured through one portal screenshot");
            Ok(Some((images, true)))
        }
        Err(e) if wayland::portal::refused(&e) => Err(e),
        Err(e) => {
            log::warn!("one portal screenshot for all monitors failed, using xcap: {e:#}");
            Ok(None)
        }
    }
}

/// Whether a Wayland compositor can be reached from here (`WAYLAND_DISPLAY` or `WAYLAND_SOCKET`).
pub(crate) fn wayland_display() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("WAYLAND_SOCKET").is_some()
}

/// The monitors as the compositor lists its outputs, for a session where xcap can't list them (no X server, #1423).
pub(crate) fn wayland_monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    wayland::xdg_output::outputs_without_xcap()
}

/// The focused window from Hyprland, KDE or Sway and its client area: `Some(None)` when there is none, `None`
/// elsewhere or when the compositor does not answer, for the caller to ask xcap.
pub(crate) fn compositor_active_window() -> Option<Option<(WindowInfo, PixelRect)>> {
    let active = match window_list_source() {
        WindowListSource::Hyprland => wayland::hyprland_ipc::active_window()?.into_iter().collect(),
        WindowListSource::Kde => wayland::kde_windows::active_window()?,
        WindowListSource::Sway => wayland::sway_ipc::active_window()?.into_iter().collect(),
        WindowListSource::X11 => return None,
    };

    if active.is_empty() {
        return Some(None);
    }

    let found = collect_hyprland_windows(active, &crate::monitors().ok()?)?;

    Some(with_client_area(found))
}

/// The window that comes first and its client area, which comes second. Hyprland and Sway only report the whole window.
fn with_client_area(found: Vec<WindowInfo>) -> Option<(WindowInfo, PixelRect)> {
    let mut found = found.into_iter();
    let window = found.next()?;
    let client = found.next().map_or(window.bounds, |c| c.bounds);

    Some((window, client))
}

/// Every window from Hyprland, ShareX's own too, as on Windows. `None` outside Hyprland or when it does not answer,
/// for the caller to ask xcap.
pub(crate) fn compositor_all_windows() -> Option<Vec<WindowInfo>> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let windows = wayland::hyprland_ipc::all_windows()?;
    collect_hyprland_windows(windows, &crate::monitors().ok()?)
}

/// Focuses a Hyprland window unless it already is. `None` outside Hyprland, else whether it already was focused.
pub(crate) fn compositor_activate(handle: u64) -> Option<bool> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let active = wayland::hyprland_ipc::active_window()?;
    if active.is_some_and(|w| w.handle == handle) {
        return Some(true);
    }
    wayland::hyprland_ipc::focus(handle).then_some(false)
}

fn hyprland_focus_available_for(signature: Option<&std::ffi::OsStr>) -> bool {
    signature.is_some_and(|s| !s.is_empty())
}

/// Whether Hyprland's IPC socket is configured in this session.
pub(crate) fn hyprland_focus_available() -> bool {
    hyprland_focus_available_for(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").as_deref())
}

/// Focuses a mapped Hyprland window owned by this process with the exact non-empty `title`.
/// Returns `false` outside Hyprland, when no window matches, or when the focus IPC call fails.
pub(crate) fn focus_own_window_by_title(title: &str) -> bool {
    focus_own_window(title, false)
}

/// Like [`focus_own_window_by_title`], also accepting the main window's ` - <percentage>%` progress suffix.
pub(crate) fn focus_own_main_window_by_title(base_title: &str) -> bool {
    focus_own_window(base_title, true)
}

fn focus_own_window(title: &str, allow_progress: bool) -> bool {
    if !hyprland_focus_available() || title.is_empty() {
        return false;
    }
    let Some(windows) = wayland::hyprland_ipc::all_windows() else { return false };
    let pid = std::process::id();
    let handle = if allow_progress {
        wayland::hyprland_ipc::select_own_window_handle_with_progress(&windows, pid, title)
    } else {
        wayland::hyprland_ipc::select_own_window_handle(&windows, pid, title)
    };
    let Some(handle) = handle else { return false };
    compositor_activate(handle).is_some()
}

/// `window` in the desktop pixels of `monitors`; `None` when its monitor is not among them.
fn window_info(w: wayland::hyprland_ipc::Window, monitors: &[MonitorInfo]) -> Option<WindowInfo> {
    let m = monitors.iter().find(|m| m.name == w.monitor)?.bounds;
    Some(window_info_on(w, m))
}

/// `window` in desktop pixels, on the monitor at `m`.
fn window_info_on(w: wayland::hyprland_ipc::Window, m: PixelRect) -> WindowInfo {
    let (x, y, width, height) = wayland::hyprland_ipc::to_desktop(&w, (m.x, m.y, m.width, m.height));
    WindowInfo { title: w.title, app_name: w.class, pid: w.pid, bounds: PixelRect { x, y, width, height }, handle: w.handle, kind: WindowKind::Window }
}

/// Hyprland's `windows` in the desktop pixels of `monitors`. With one monitor its name may differ (Xwayland can call it
/// "screen" where Hyprland says "eDP-1"): the windows are on it all the same. `None`, for the caller to ask xcap, when
/// the names differ and which monitor is which can't be told.
fn collect_hyprland_windows(windows: Vec<wayland::hyprland_ipc::Window>, monitors: &[MonitorInfo]) -> Option<Vec<WindowInfo>> {
    // Names that match no monitor (the two lists disagree) must not read as "no windows".
    if windows.is_empty() || windows.iter().any(|w| monitors.iter().any(|m| m.name == w.monitor)) {
        return Some(windows.into_iter().filter_map(|w| window_info(w, monitors)).collect());
    }
    if let [only] = monitors
        && windows.iter().all(|w| w.monitor == windows[0].monitor)
    {
        return Some(windows.into_iter().map(|w| window_info_on(w, only.bounds)).collect());
    }
    log::warn!("the compositor's monitor names match none of the monitors; its window list is not used");
    None
}

/// Which list [`spawn_window_list`] reads; `X11` when no compositor's is used and xcap asks the X server.
pub(crate) fn window_list_source() -> WindowListSource {
    let wayland = wayland_display();
    let kde = wayland && wayland::kwin::is_kde_session() && !ashpd::is_sandboxed();
    choose_window_list(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some(), kde, wayland && std::env::var_os("SWAYSOCK").is_some())
}

fn choose_window_list(hyprland: bool, kde: bool, sway: bool) -> WindowListSource {
    match (hyprland, kde, sway) {
        (true, ..) => WindowListSource::Hyprland,
        (_, true, _) => WindowListSource::Kde,
        (_, _, true) => WindowListSource::Sway,
        _ => WindowListSource::X11,
    }
}

/// The compositor's window list (Hyprland, KDE or Sway), read on a thread so it overlaps the grab. `None` elsewhere.
pub(crate) fn spawn_window_list() -> Option<WindowList> {
    let list: fn() -> Option<Vec<wayland::hyprland_ipc::Window>> = match window_list_source() {
        WindowListSource::Hyprland => wayland::hyprland_ipc::windows,
        WindowListSource::Kde => wayland::kde_windows::windows,
        WindowListSource::Sway => wayland::sway_ipc::windows,
        WindowListSource::X11 => return None,
    };
    let thread = std::thread::Builder::new().name("window-list".into()).spawn(list).ok()?;
    Some(WindowList(thread))
}

pub(crate) struct WindowList(std::thread::JoinHandle<Option<Vec<wayland::hyprland_ipc::Window>>>);

impl WindowList {
    /// The windows in the desktop pixels of `monitors`, ShareX's own too: Region Capture's overlay is not open yet when
    /// they are listed. `None` when the compositor did not answer.
    pub(crate) fn collect(self, monitors: &[MonitorInfo]) -> Option<Vec<WindowInfo>> {
        collect_hyprland_windows(self.0.join().ok()??, monitors)
    }
}

/// How long the direct grab may take before xcap is used instead. libwayshot waits for the compositor without a
/// timeout, and a frame that fails before it is described (an output turned off between listing and capture) would
/// wait forever, on the UI thread.
const GRAB_DEADLINE: Duration = Duration::from_millis(750);

/// The same where there is no xcap to use instead ([`direct_capture_required`]): a slow compositor gets its time, as a
/// failed capture is all there is otherwise.
const NO_XCAP_GRAB_DEADLINE: Duration = Duration::from_secs(5);

/// Set while a direct grab runs, so one that never returns keeps later captures on xcap instead of piling up threads.
static GRAB_RUNNING: AtomicBool = AtomicBool::new(false);
/// Separate guard for the single-connection Wayland desktop path so its timeout never blocks fallback `direct_capture_required`.
static DIRECT_DESKTOP_RUNNING: AtomicBool = AtomicBool::new(false);

/// What [`with_deadline`] got.
#[derive(Debug, PartialEq)]
enum Deadline<T> {
    Done(T),
    /// `f` is still running on its thread; its result will be dropped.
    TimedOut,
    /// An earlier `f` is still running, so this one was not started.
    Busy,
}

/// Runs `f` on its own thread and waits for it up to `deadline`. `running` is set from the start until `f` returns
/// (or panics), and while it is set no other `f` starts. A thread left behind owns everything it uses and only drops
/// its result.
fn with_deadline<T: Send + 'static>(running: &'static AtomicBool, deadline: Duration, f: impl FnOnce() -> T + Send + 'static) -> Deadline<T> {
    if running.swap(true, Ordering::AcqRel) {
        return Deadline::Busy;
    }
    struct Clear(&'static AtomicBool);
    impl Drop for Clear {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let (send, receive) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("wayland-grab".into()).spawn(move || {
        let _clear = Clear(running);
        let _ = send.send(f());
    });
    if spawned.is_err() {
        running.store(false, Ordering::Release);
        return Deadline::TimedOut;
    }
    match receive.recv_timeout(deadline) {
        Ok(v) => Deadline::Done(v),
        // Timeout, or the thread panicked (the sender dropped without a value).
        Err(_) => Deadline::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_list_comes_from_the_compositor_first() {
        assert_eq!(choose_window_list(true, true, true), WindowListSource::Hyprland);
        assert_eq!(choose_window_list(false, true, true), WindowListSource::Kde);
        assert_eq!(choose_window_list(false, false, true), WindowListSource::Sway);
        assert_eq!(choose_window_list(false, false, false), WindowListSource::X11);
    }

    #[test]
    fn a_slow_grab_falls_back_and_blocks_new_ones_until_it_ends() {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let (release, wait) = mpsc::channel::<()>();
        let slow = with_deadline(&RUNNING, Duration::from_millis(20), move || {
            let _ = wait.recv();
            1
        });
        assert_eq!(slow, Deadline::TimedOut);
        // The stuck grab still runs, so the next capture does not start another one.
        assert_eq!(with_deadline(&RUNNING, Duration::from_secs(1), || 2), Deadline::Busy);
        release.send(()).unwrap();
        let start = std::time::Instant::now();
        while RUNNING.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        assert_eq!(with_deadline(&RUNNING, Duration::from_secs(1), || 3), Deadline::Done(3));
    }

    #[test]
    fn a_panicking_grab_falls_back_and_frees_the_slot() {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        assert_eq!(with_deadline(&RUNNING, Duration::from_secs(1), || -> i32 { panic!("grab failed") }), Deadline::TimedOut);
        let start = std::time::Instant::now();
        while RUNNING.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        assert_eq!(with_deadline(&RUNNING, Duration::from_secs(1), || 4), Deadline::Done(4));
    }

    #[test]
    fn kde_uses_kwin_then_one_portal_shot_then_xcap() {
        use ashpd::desktop::ResponseError;
        let shot = |v: u8| Ok(vec![RgbaImage::from_pixel(1, 1, image::Rgba([v; 4]))]);
        let refused = || Err(anyhow::anyhow!("NoAuthorized"));

        let (images, from_portal) = first_kde_capture(|| shot(1), || panic!("KWin already worked")).unwrap().unwrap();
        assert_eq!((images[0].get_pixel(0, 0)[0], from_portal), (1, false));
        let (images, from_portal) = first_kde_capture(refused, || shot(2)).unwrap().unwrap();
        assert_eq!((images[0].get_pixel(0, 0)[0], from_portal), (2, true));
        assert!(first_kde_capture(refused, || Err(anyhow::anyhow!("no portal"))).unwrap().is_none());

        // Turned down by the user: going on to xcap could ask them again.
        for answer in [ResponseError::Cancelled, ResponseError::Other] {
            let denied = || Err(anyhow::Error::from(ashpd::Error::Response(answer)).context("portal"));
            assert!(first_kde_capture(refused, denied).is_err());
        }
    }

    #[test]
    fn one_portal_shot_comes_before_xcap_unless_the_request_gets_no_picture() {
        use ashpd::desktop::ResponseError;
        let uri = || Ok("file:///tmp/shot.png".to_owned());
        let image = |_| Ok(vec![RgbaImage::new(1, 1)]);

        assert_eq!(one_portal_capture(uri, image).unwrap().unwrap().len(), 1);
        assert!(one_portal_capture(|| Err(anyhow::anyhow!("no portal")), image).unwrap().is_none());
        let denied = || Err(anyhow::Error::from(ashpd::Error::Response(ResponseError::Cancelled)).context("portal"));
        assert!(one_portal_capture(denied, image).is_err());
        // The user has answered: a picture that can't be used does not go on to xcap.
        assert!(one_portal_capture(uri, |_| Err(anyhow::anyhow!("unreadable"))).is_err());
    }

    #[test]
    fn pointer_mapping_uses_post_gap_correction_monitor_bounds() {
        // Two touching 1.25x monitors: 1707 logical + 1707 logical; second monitor's rounded x=2134 overlaps by 1px
        // with first monitor's adopted width 2135, so `close_monitor_gaps` shifts monitor 1 to x=2135.
        let mut monitors = vec![
            MonitorInfo {
                name: "DP-1".into(),
                primary: true,
                bounds: PixelRect { x: 0, y: 0, width: 2135, height: 1200 },
                scale_factor: 1.25,
                logical: (0.0, 0.0, 1707.0, 960.0),
                id: 0,
            },
            MonitorInfo {
                name: "DP-2".into(),
                primary: false,
                bounds: PixelRect { x: 2134, y: 0, width: 2135, height: 1200 },
                scale_factor: 1.25,
                logical: (1707.0, 0.0, 1707.0, 960.0),
                id: 0,
            },
        ];
        let logical = vec![(0.0, 0.0, 1707.0, 960.0), (1707.0, 0.0, 1707.0, 960.0)];
        // Pointer at the left edge of monitor 2 in logical coordinates: (1707.0, 100.0).
        let before = wayland_pointer_to_desktop(Some((1707.0, 100.0)), &logical, &monitors);
        assert_eq!(before, Some((2134, 125)));

        crate::close_monitor_gaps(&mut monitors);
        let after = wayland_pointer_to_desktop(Some((1707.0, 100.0)), &logical, &monitors);
        assert_eq!(after, Some((2135, 125)));
    }

    fn hyprland_window(title: &str, pid: u32, monitor: &str, rect: (f64, f64, f64, f64)) -> wayland::hyprland_ipc::Window {
        wayland::hyprland_ipc::Window { title: title.into(), class: String::new(), pid, handle: 0x20, monitor: monitor.into(), rect, monitor_size: (3072.0, 1728.0) }
    }

    fn monitor(name: &str, x: i32) -> MonitorInfo {
        MonitorInfo { id: 1, name: name.into(), primary: x == 0, bounds: PixelRect { x, y: 0, width: 3840, height: 2160 }, scale_factor: 1.25, logical: (x as f32 / 1.25, 0.0, 3072.0, 1728.0) }
    }

    #[test]
    fn hyprland_windows_keep_sharexs_own() {
        let own = std::process::id();
        let windows = vec![hyprland_window("ShareX", own, "eDP-1", (212.0, 38.0, 2848.0, 1678.0)), hyprland_window("Terminal", own + 1, "eDP-1", (10.0, 20.0, 400.0, 300.0))];
        let found = collect_hyprland_windows(windows, &[monitor("eDP-1", 0)]).unwrap();
        assert_eq!(found.iter().map(|w| (w.title.as_str(), w.pid)).collect::<Vec<_>>(), [("ShareX", own), ("Terminal", own + 1)]);
        assert_eq!(found[0].bounds, PixelRect { x: 265, y: 48, width: 3560, height: 2097 });
        assert!(collect_hyprland_windows(Vec::new(), &[monitor("eDP-1", 0)]).is_some_and(|w| w.is_empty()));
    }

    #[test]
    fn hyprland_focus_is_disabled_without_signature() {
        assert!(!hyprland_focus_available_for(None));
        assert!(!hyprland_focus_available_for(Some(std::ffi::OsStr::new(""))));
        assert!(hyprland_focus_available_for(Some(std::ffi::OsStr::new("instance-1"))));
    }

    #[test]
    fn hyprland_windows_go_to_the_only_monitor_whatever_its_name() {
        let window = || hyprland_window("ShareX", 7, "eDP-1", (212.0, 38.0, 2848.0, 1678.0));
        let found = collect_hyprland_windows(vec![window()], &[monitor("screen", 0)]).unwrap();
        assert_eq!(found[0].bounds, PixelRect { x: 265, y: 48, width: 3560, height: 2097 });
        // Which monitor is which can't be told: xcap's list is used, not one with windows in the wrong place.
        assert!(collect_hyprland_windows(vec![window()], &[monitor("screen", 0), monitor("screen2", 3840)]).is_none());
        let other = hyprland_window("Terminal", 8, "DP-1", (0.0, 0.0, 100.0, 100.0));
        assert!(collect_hyprland_windows(vec![window(), other], &[monitor("screen", 0)]).is_none());
    }

    #[test]
    fn the_client_area_is_the_second_window_or_the_whole_one() {
        let whole = hyprland_window("Terminal", 8, "eDP-1", (100.0, 100.0, 800.0, 600.0));
        let inside = hyprland_window("Terminal", 8, "eDP-1", (100.0, 128.0, 800.0, 572.0));
        let active = |windows| with_client_area(collect_hyprland_windows(windows, &[monitor("eDP-1", 0)]).unwrap());

        let (window, client) = active(vec![whole.clone(), inside]).unwrap();
        assert_eq!(window.bounds, PixelRect { x: 125, y: 125, width: 1000, height: 750 });
        assert_eq!(client, PixelRect { x: 125, y: 160, width: 1000, height: 715 });

        let (window, client) = active(vec![whole]).unwrap();
        assert_eq!(client, window.bounds);
        assert!(active(Vec::new()).is_none());
    }
}
