//! Screen capture: monitors, the virtual screen and top-level windows.
//!
//! Captures use xcap (Windows: GDI, macOS: CoreGraphics, Linux: X11). On Wayland they come from ext-image-copy-capture
//! or wlr-screencopy where the compositor has one, else KWin or the XDG desktop portal, and from xcap as the last resort.
//! The virtual screen is composed in capture pixels, the physical pixels on Windows and Linux; on macOS monitor
//! positions are in points and are scaled by the largest monitor scale.

use anyhow::{Context, Result};
use image::RgbaImage;

pub mod hdr;
pub mod health;
pub mod input;
pub mod profile;
mod resize;
pub mod scrolling;
pub mod transparent;
mod sys;

pub use sys::{CAN_CORRECT_HDR, CAN_HIDE_DESKTOP_ICONS, CAN_HIDE_TASKBAR};

/// A rectangle in capture pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn right(&self) -> i32 {
        self.x + self.width as i32
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height as i32
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn contains_rect(&self, other: &PixelRect) -> bool {
        other.x >= self.x && other.y >= self.y && other.right() <= self.right() && other.bottom() <= self.bottom()
    }

    pub fn intersect(&self, other: &PixelRect) -> Option<PixelRect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        (r > x && b > y).then(|| PixelRect { x, y, width: (r - x) as u32, height: (b - y) as u32 })
    }

    pub fn union(&self, other: &PixelRect) -> PixelRect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        PixelRect { x, y, width: (self.right().max(other.right()) - x) as u32, height: (self.bottom().max(other.bottom()) - y) as u32 }
    }

    pub fn offset(&self, dx: i32, dy: i32) -> PixelRect {
        PixelRect { x: self.x + dx, y: self.y + dy, ..*self }
    }
}

/// A monitor of the virtual screen.
#[derive(Clone, Debug)]
pub struct MonitorInfo {
    pub name: String,
    pub primary: bool,
    /// Bounds in capture pixels (desktop coordinates).
    pub bounds: PixelRect,
    /// The monitor's scale factor (1.0 = 96 DPI on Windows).
    pub scale_factor: f32,
    /// Bounds in the platform's logical desktop coordinates, to match with UI displays.
    pub logical: (f32, f32, f32, f32),
    /// The system's id of the monitor (xcap's `Monitor::id`; on macOS the `CGDirectDisplayID`, which GPUI's display
    /// ids are too), 0 when unknown.
    pub id: u32,
}

impl MonitorInfo {
    /// Desktop pixels per window point on this monitor: `scale_factor` when `floor(bounds.width / scale_factor)`
    /// matches `floor(logical.2)` (xcap rounds logical width down at fractional scales on X11), else
    /// `bounds.width / logical.2` (for mixed-scale Wayland and macOS), or `scale_factor.max(0.1)` when `logical.2` is
    /// not a positive finite number.
    pub fn pixels_per_point(&self) -> f32 {
        let scale = if self.scale_factor.is_finite() { self.scale_factor.max(0.1) } else { 0.1 };
        if !(self.logical.2.is_finite() && self.logical.2 > 0.0) {
            return scale;
        }
        if (self.bounds.width as f32 / scale).floor() == self.logical.2.floor() {
            scale
        } else {
            self.bounds.width as f32 / self.logical.2
        }
    }
}

/// A visible top-level window, or on Windows its client area or a control inside it (`kind`).
#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub title: String,
    pub app_name: String,
    pub pid: u32,
    /// Bounds in capture pixels (desktop coordinates), without invisible resize borders.
    pub bounds: PixelRect,
    /// The native handle: the `HWND` on Windows, the X11 window or `CGWindowID` elsewhere; 0 when unknown.
    pub handle: u64,
    /// What the rectangle is: the window itself, its client area or a control inside it. Only Windows lists client
    /// areas and controls.
    pub kind: WindowKind,
}

/// What a [`WindowInfo`] rectangle is (`SimpleWindowInfo.IsWindow` and `WindowsRectangleList`'s child windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowKind {
    /// A top-level window (`IsWindow`).
    #[default]
    Window,
    /// A window's client area: the window's handle and title with the bounds of `GetClientRect`, listed when they
    /// differ from the window's.
    ClientArea,
    /// A control inside a window (a child window on Windows). Region Capture leaves these out unless it detects
    /// controls (`RegionCaptureOptions.DetectControls`).
    Control,
}

impl WindowKind {
    /// `SimpleWindowInfo.IsWindow`: a top-level window, not its client area or a control. Only these name a capture
    /// (`%t`, the window's title and process) and give Region Capture's result a window handle.
    pub fn is_window(self) -> bool {
        self == WindowKind::Window
    }
}

/// A frozen image of every monitor.
pub struct Screenshot {
    /// The composed virtual screen.
    pub image: RgbaImage,
    /// Optional straight-BGRA bytes (`alpha = 255`, same dimensions as `image`), pre-built on the Wayland direct
    /// capture path so Region Capture can upload GPU tiles without swizzling RGBA back to BGRA.
    pub bgra: Option<Vec<u8>>,
    /// Desktop position of the image's top-left pixel.
    pub origin: (i32, i32),
    pub monitors: Vec<MonitorInfo>,
    /// Top-level windows, topmost first, in desktop coordinates.
    pub windows: Vec<WindowInfo>,
    /// The pointer in desktop pixels when the screen was captured, where the platform tells it at capture time but
    /// not through [`cursor_position`] (Hyprland); `None` elsewhere. Prefer [`Screenshot::pointer`].
    pub pointer: Option<(i32, i32)>,
}

impl Screenshot {
    /// The pointer position: the one read at capture time, else [`cursor_position`] now.
    pub fn pointer(&self) -> Option<(i32, i32)> {
        self.pointer.or_else(cursor_position)
    }

    /// The virtual screen in desktop coordinates.
    pub fn bounds(&self) -> PixelRect {
        PixelRect { x: self.origin.0, y: self.origin.1, width: self.image.width(), height: self.image.height() }
    }

    /// The monitor containing a desktop point, or the nearest one.
    pub fn monitor_at(&self, x: i32, y: i32) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| m.bounds.contains(x, y)).or_else(|| {
            self.monitors.iter().min_by_key(|m| {
                let cx = x.clamp(m.bounds.x, m.bounds.right() - 1);
                let cy = y.clamp(m.bounds.y, m.bounds.bottom() - 1);
                ((cx - x) as i64).pow(2) + ((cy - y) as i64).pow(2)
            })
        })
    }

    /// Crops a desktop rectangle out of the screenshot.
    pub fn crop(&self, rect: PixelRect) -> Option<RgbaImage> {
        let local = rect.offset(-self.origin.0, -self.origin.1);
        let image_rect = PixelRect { x: 0, y: 0, width: self.image.width(), height: self.image.height() };
        let r = local.intersect(&image_rect)?;
        Some(image::imageops::crop_imm(&self.image, r.x as u32, r.y as u32, r.width, r.height).to_image())
    }
}

/// Converts xcap monitor coordinates `(x, y, width, height)` and `scale` into `(bounds, logical)`:
/// - Windows: xcap returns physical pixels; `logical` divides by `scale`.
/// - macOS: xcap returns logical points; `bounds` scales by `max_scale` so every monitor shares one pixel grid.
/// - Linux (corrected afterwards, `sys::linux::geometry`): xcap divides XRandR physical pixels by `scale` in
///   `Monitor::{x,y,width,height}` while `capture_image` captures the undivided physical pixels, so `bounds` multiplies
///   back by `scale` and `logical` keeps xcap's logical coordinates instead of dividing by `scale` a second time.
fn monitor_geometry(os: &str, raw: (i32, i32, u32, u32), scale: f32, max_scale: f32) -> (PixelRect, (f32, f32, f32, f32)) {
    let (x, y, w, h) = raw;
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let max_scale = if max_scale.is_finite() && max_scale > 0.0 { max_scale } else { 1.0 };
    match os {
        "macos" => {
            let bounds = PixelRect {
                x: (x as f32 * max_scale).round() as i32,
                y: (y as f32 * max_scale).round() as i32,
                width: (w as f32 * max_scale).round() as u32,
                height: (h as f32 * max_scale).round() as u32,
            };
            (bounds, (x as f32, y as f32, w as f32, h as f32))
        }
        "linux" => {
            let bounds = PixelRect {
                x: (x as f32 * scale).round() as i32,
                y: (y as f32 * scale).round() as i32,
                width: (w as f32 * scale).round() as u32,
                height: (h as f32 * scale).round() as u32,
            };
            (bounds, (x as f32, y as f32, w as f32, h as f32))
        }
        _ => {
            let bounds = PixelRect { x, y, width: w, height: h };
            (bounds, (x as f32 / scale, y as f32 / scale, w as f32 / scale, h as f32 / scale))
        }
    }
}

/// Whether [`capture_all`] should keep a monitor's captured image dimensions instead of resizing it to `bounds`.
/// On Linux xcap truncates `physical / scale` to integers in `Monitor::{width,height}`, so multiplying back by
/// `scale` can miss the real capture size by a pixel or two at fractional scales (e.g. `2560 / 1.5 = 1706 -> 2559`).
/// Adopting the captured dimensions avoids a Triangle resize that blurs the whole screenshot.
///
/// Only a size within what that truncation can lose is adopted (less than `scale` pixels on each axis, plus one for
/// the rounding): an image of another size is another scale (xcap reports the largest scale for every output on
/// mixed-scale Wayland, #544), so it is resized to `bounds` and the monitors keep fitting together.
fn should_adopt_captured_size(os: &str, bounds: (u32, u32), captured: (u32, u32), scale: f32) -> bool {
    if os != "linux" || captured.0 == 0 || captured.1 == 0 {
        return false;
    }
    let slack = if scale.is_finite() { scale.max(1.0).ceil() as u32 + 1 } else { 2 };
    captured.0.abs_diff(bounds.0) <= slack && captured.1.abs_diff(bounds.1) <= slack
}

/// Moves monitors that touch in logical coordinates so they touch in capture pixels too (Linux, #544). Each origin
/// is `logical * scale` rounded and each adopted width the captured one, so at a fractional scale a neighbour can
/// start a pixel or two inside or past the edge before it, which leaves a gap or an overlap in the composed screen.
/// Only an offset that small is closed; monitors that don't touch are left where they are.
fn close_monitor_gaps(infos: &mut [MonitorInfo]) {
    const SLACK: i32 = 2;
    let touches = |a: f32, b: f32| (a - b).abs() < 0.5;
    let overlaps = |a0: f32, a1: f32, b0: f32, b1: f32| a0 < b1 && b0 < a1;
    for horizontal in [true, false] {
        let mut order: Vec<usize> = (0..infos.len()).collect();
        order.sort_by_key(|&i| if horizontal { infos[i].bounds.x } else { infos[i].bounds.y });
        for (n, &b) in order.iter().enumerate() {
            for &a in &order[..n] {
                let (la, lb) = (infos[a].logical, infos[b].logical);
                let (ra, rb) = (infos[a].bounds, infos[b].bounds);
                if horizontal && touches(la.0 + la.2, lb.0) && overlaps(la.1, la.1 + la.3, lb.1, lb.1 + lb.3) && (rb.x - ra.right()).abs() <= SLACK {
                    infos[b].bounds.x = ra.right();
                } else if !horizontal && touches(la.1 + la.3, lb.1) && overlaps(la.0, la.0 + la.2, lb.0, lb.0 + lb.2) && (rb.y - ra.bottom()).abs() <= SLACK {
                    infos[b].bounds.y = ra.bottom();
                }
            }
        }
    }
}

/// [`close_monitor_gaps`] on Linux; the other systems place their monitors exactly.
fn close_linux_monitor_gaps(infos: &mut [MonitorInfo]) {
    if cfg!(target_os = "linux") {
        close_monitor_gaps(infos);
    }
}

/// Gives each monitor its captured image's size where they differ by a rounding only ([`should_adopt_captured_size`]),
/// and closes the gaps that leaves.
fn adopt_captured_sizes(infos: &mut [MonitorInfo], shots: &[RgbaImage]) {
    for (info, shot) in infos.iter_mut().zip(shots) {
        if should_adopt_captured_size(std::env::consts::OS, (info.bounds.width, info.bounds.height), shot.dimensions(), info.scale_factor) {
            (info.bounds.width, info.bounds.height) = shot.dimensions();
        }
    }
    close_linux_monitor_gaps(infos);
}

/// The monitors' friendly names (`Screen.DisplayName`, "DELL U2720Q") by their device names (`MonitorInfo::name`,
/// `\\.\DISPLAY2`), where the system gives them (Windows); empty elsewhere.
pub fn monitor_display_names() -> Vec<(String, String)> {
    sys::monitor_display_names()
}

/// Lists the monitors.
pub fn monitors() -> Result<Vec<MonitorInfo>> {
    if let Some(monitors) = sys::fallback_monitors() {
        return monitors;
    }
    Ok(list_monitors()?.infos)
}

/// Where the monitors are listed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MonitorSource {
    /// xcap's list, as everywhere xcap can list them (X11, Wayland with Xwayland, Windows, macOS).
    Xcap,
    /// The compositor's outputs, where xcap can't list the monitors: on a Wayland session that is still a working one
    /// (#1423).
    WaylandOutputs,
    /// Nothing else to ask: xcap's own error is the answer.
    XcapError,
}

/// Which list to use, given whether xcap could list the monitors and whether a Wayland compositor can be reached.
fn monitor_source(xcap_listed: bool, wayland_display: bool) -> MonitorSource {
    match (xcap_listed, wayland_display) {
        (true, _) => MonitorSource::Xcap,
        (false, true) => MonitorSource::WaylandOutputs,
        (false, false) => MonitorSource::XcapError,
    }
}

/// The monitors a capture works on, and xcap's own list of them when xcap could make one: it grabs the pixels when the
/// compositor can't be asked for them directly. Without it (`xcap` is `None`) only a direct grab can capture.
struct Listed {
    xcap: Option<Vec<xcap::Monitor>>,
    infos: Vec<MonitorInfo>,
}

fn list_monitors() -> Result<Listed> {
    let xcap = xcap_monitors();
    match monitor_source(xcap.is_ok(), sys::wayland_display()) {
        MonitorSource::Xcap => {
            let list = xcap?;
            let infos = monitor_infos(&list)?;
            Ok(Listed { xcap: Some(list), infos })
        }
        MonitorSource::WaylandOutputs => {
            let why = xcap.err().map(|e| format!("{e:#}")).unwrap_or_default();
            log::debug!("xcap can't list the monitors ({why}); using the Wayland outputs");
            let mut infos = sys::wayland_monitors().with_context(|| format!("listing monitors: xcap failed ({why}), and so did the Wayland outputs"))?;
            // The same geometry rules as xcap's list.
            sys::correct_monitors(&mut infos);
            close_linux_monitor_gaps(&mut infos);
            Ok(Listed { xcap: None, infos })
        }
        MonitorSource::XcapError => Err(xcap.err().unwrap_or_else(|| anyhow::anyhow!("listing monitors"))),
    }
}

/// xcap's monitors, or an error where xcap's Wayland backend would panic instead of listing them (a compositor
/// without xdg-output 3, such as WSLg's), so the callers report it and the app keeps running.
fn xcap_monitors() -> Result<Vec<xcap::Monitor>> {
    if let Some(reason) = sys::xcap_unsupported() {
        anyhow::bail!(reason);
    }
    xcap::Monitor::all().context("listing monitors")
}

/// [`MonitorInfo`] for each of xcap's monitors, in the same order.
fn monitor_infos(list: &[xcap::Monitor]) -> Result<Vec<MonitorInfo>> {
    let max_scale = list.iter().filter_map(|m| m.scale_factor().ok()).fold(1.0f32, f32::max);
    let mut out = Vec::with_capacity(list.len());
    let mut primary_answers = Vec::with_capacity(list.len());
    // On Linux xcap asks X for it, and with no DISPLAY it looks up a host of that name, once per monitor.
    let ask_primary = !cfg!(target_os = "linux") || std::env::var_os("DISPLAY").is_some();
    for m in list {
        let scale = m.scale_factor().unwrap_or(1.0);
        let raw = (m.x()?, m.y()?, m.width()?, m.height()?);
        let (bounds, logical) = monitor_geometry(std::env::consts::OS, raw, scale, max_scale);
        let primary = if ask_primary { m.is_primary().ok() } else { None };
        primary_answers.push(primary);
        out.push(MonitorInfo { id: m.id().unwrap_or(0), name: m.name().unwrap_or_default(), primary: primary.unwrap_or(false), bounds, scale_factor: scale, logical });
    }
    sys::correct_monitors(&mut out);
    close_linux_monitor_gaps(&mut out);
    #[cfg(target_os = "linux")]
    if primary_unknown(&primary_answers) {
        sys::mark_primary(&mut out);
    }
    Ok(out)
}

/// Whether nothing could say which monitor is primary, as xcap 0.11 on Wayland with no X server. An X server that
/// names none has answered.
#[cfg(any(target_os = "linux", test))]
fn primary_unknown(answers: &[Option<bool>]) -> bool {
    !answers.is_empty() && answers.iter().all(Option::is_none)
}

/// While it is kept, windows opened on this thread appear without the system's open animation (Windows:
/// `DWMWA_TRANSITIONS_FORCEDISABLED`, set before each window is first shown, like ShareX's Region Capture window). GPUI
/// opens a window asynchronously, so the guard is kept until the windows it is for have opened. Elsewhere it does
/// nothing.
pub struct OpenAnimationOff(#[allow(dead_code)] sys::OpenAnimationOff);

pub fn open_animation_off() -> OpenAnimationOff {
    OpenAnimationOff(sys::open_animation_off())
}

/// One xcap image per monitor (`list[i]` for `infos[i]`), in order; the first monitor that fails, in that order, fails
/// the whole grab.
fn grab_monitors_in_turn(list: &[xcap::Monitor], infos: &[MonitorInfo]) -> Result<Vec<RgbaImage>> {
    list.iter().zip(infos).map(|(m, info)| grab_monitor(m, info)).collect()
}

fn grab_monitor(monitor: &xcap::Monitor, info: &MonitorInfo) -> Result<RgbaImage> {
    // macOS: xcap's capture draws the pointer's window too (#1510); our own leaves it out.
    #[cfg(target_os = "macos")]
    match monitor.id().ok().and_then(sys::macos_capture::display_image) {
        Some(image) => return Ok(image),
        None => log::debug!("capture of {} without the pointer failed; using xcap's capture, which has it", info.name),
    }
    monitor.capture_image().with_context(|| format!("capturing {}", info.name))
}

/// Monitor pixels captured without xcap ([`sys::direct_capture`]): one upright image per monitor, in the order of
/// the monitor list, and the pointer when it was read meanwhile.
pub(crate) struct DirectCapture {
    pub images: Vec<RgbaImage>,
    pub pointer: Option<(i32, i32)>,
}

/// Full desktop captured in a single Wayland connection (monitors + pixels + optional BGRA + pointer).
pub(crate) struct DirectDesktop {
    pub monitors: Vec<MonitorInfo>,
    pub images: Vec<RgbaImage>,
    pub bgra: Option<Vec<u8>>,
    pub logical: Vec<(f64, f64, f64, f64)>,
    pub raw_pointer: Option<(f64, f64)>,
}

/// Call once when the app starts. On Linux under KDE Wayland it makes direct screenshots available to an AppImage or
/// `.tar.gz` install (`sys::prepare_kde_capture`); elsewhere it does nothing.
pub fn prepare_capture() {
    #[cfg(target_os = "linux")]
    sys::prepare_kde_capture();
}

/// Call when the app quits, to remove what [`prepare_capture`] left on disk.
pub fn release_capture() {
    #[cfg(target_os = "linux")]
    sys::release_kde_capture();
}

/// Lists the rectangles Region Capture can select by hovering: visible top-level windows topmost first, with
/// their client areas and (on Windows) child controls. Minimized and empty windows are skipped.
pub fn windows() -> Vec<WindowInfo> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::window_rectangles(true)
    }
    #[cfg(not(target_os = "windows"))]
    {
        xcap_windows()
    }
}

/// Every window, minimized or on another workspace too: Hyprland's own list there, else xcap's.
#[cfg(not(target_os = "windows"))]
fn all_windows() -> Vec<WindowInfo> {
    sys::compositor_all_windows().unwrap_or_else(xcap_windows)
}

/// The largest monitor scale, 1 when the monitors can't be listed: on macOS, desktop pixels are global points times
/// this (the monitors, the window list and the pointer).
#[cfg(not(target_os = "windows"))]
pub(crate) fn max_monitor_scale() -> f32 {
    xcap_monitors().ok().map(|l| l.iter().filter_map(|m| m.scale_factor().ok()).fold(1.0f32, f32::max)).unwrap_or(1.0)
}

/// How many desktop pixels one unit of an xcap window rectangle is: on macOS xcap gives points, scaled like the
/// monitors ([`max_monitor_scale`]); elsewhere 1 (Linux maps them afterwards in [`sys::window_rects`]).
#[cfg(not(target_os = "windows"))]
fn xcap_window_scale() -> f32 {
    if cfg!(target_os = "macos") {
        max_monitor_scale()
    } else {
        1.0
    }
}

/// An xcap window rectangle `(x, y, width, height)` in desktop pixels, `scale` pixels per unit
/// ([`xcap_window_scale`]).
#[cfg(not(target_os = "windows"))]
fn xcap_window_rect((x, y, width, height): (i32, i32, u32, u32), scale: f32) -> PixelRect {
    PixelRect {
        x: (x as f32 * scale).round() as i32,
        y: (y as f32 * scale).round() as i32,
        width: (width as f32 * scale).round() as u32,
        height: (height as f32 * scale).round() as u32,
    }
}

/// An xcap window, `scale` desktop pixels per unit ([`xcap_window_scale`]); `None` when it has no place.
#[cfg(not(target_os = "windows"))]
fn xcap_window_info(w: &xcap::Window, scale: f32) -> Option<WindowInfo> {
    Some(WindowInfo {
        title: w.title().unwrap_or_default(),
        app_name: w.app_name().unwrap_or_default(),
        pid: w.pid().unwrap_or(0),
        bounds: xcap_window_rect((w.x().ok()?, w.y().ok()?, w.width().ok()?, w.height().ok()?), scale),
        handle: w.id().map(u64::from).unwrap_or(0),
        kind: WindowKind::Window,
    })
}

/// Whether xcap's window is one of the `app_windows` ([`sys::app_window_ids`]), or any where every window is one.
#[cfg(not(target_os = "windows"))]
fn is_app_window(w: &xcap::Window, app_windows: Option<&std::collections::HashSet<u32>>) -> bool {
    app_windows.is_none_or(|ids| w.id().is_ok_and(|id| ids.contains(&id)))
}

#[cfg(not(target_os = "windows"))]
fn xcap_windows() -> Vec<WindowInfo> {
    let max_scale = xcap_window_scale();
    let Ok(list) = xcap::Window::all() else { return Vec::new() };
    // macOS lists the menu bar, the Dock, Notification Centre and the pointer's window too: only app windows count.
    // ShareX's own windows count as well, as on Windows: Region Capture's overlay is not open yet when it lists them.
    let app_windows = sys::app_window_ids();
    let mut windows: Vec<WindowInfo> = list
        .iter()
        .filter(|w| !w.is_minimized().unwrap_or(true) && is_app_window(w, app_windows.as_ref()))
        .filter_map(|w| xcap_window_info(w, max_scale))
        .filter(|w| w.bounds.width > 0 && w.bounds.height > 0)
        .collect();
    sys::window_rects(&mut windows.iter_mut().map(|w| &mut w.bounds).collect::<Vec<_>>());
    windows
}

/// Captures every monitor and composes the virtual screen, without the cursor.
pub fn capture_all() -> Result<Screenshot> {
    capture_all_with_cursor(false)
}

/// [`capture_all`], with the compositor drawing the cursor into the pixels when `include_cursor` is set. Only a
/// Wayland compositor with `ext-image-copy-capture` or `wlr-screencopy` does (`PaintCursors` / `overlay_cursor`,
/// #1594), and KWin; everywhere else the cursor is not in the pixels, and [`cursor_image`] has it for the caller to draw
/// (Windows, X11, macOS) or there is none (other compositors).
pub fn capture_all_with_cursor(include_cursor: bool) -> Result<Screenshot> {
    capture_all_impl(include_cursor, false, true)
}

/// [`capture_all_with_cursor`], also retaining pre-built BGRA bytes on [`Screenshot::bgra`] when captured from a
/// single-pass BGRA/BGRx Wayland buffer so Region Capture can skip RGBA->BGRA tile swizzling.
pub fn capture_all_for_region(include_cursor: bool) -> Result<Screenshot> {
    capture_all_impl(include_cursor, true, true)
}

fn retain_matching_bgra(
    bgra: Option<Vec<u8>>,
    captured_dims: Option<(u32, u32)>,
    composed_dims: (u32, u32),
) -> Option<Vec<u8>> {
    if captured_dims != Some(composed_dims) {
        return None;
    }
    let expected_len = (composed_dims.0 as usize)
        .checked_mul(composed_dims.1 as usize)
        .and_then(|px| px.checked_mul(4))?;
    bgra.filter(|b| b.len() == expected_len)
}

/// `list_windows`: whether the screenshot lists the windows; a capture that only crops a rectangle out does not need them.
fn capture_all_impl(include_cursor: bool, want_bgra: bool, list_windows: bool) -> Result<Screenshot> {
    profile::mark("capture: start");
    #[cfg(target_os = "macos")]
    sys::macos_windows::ensure_screen_access()?;
    // Hyprland lists its own windows (xcap sees none of the native Wayland ones); elsewhere they are listed first.
    let compositor_windows = if list_windows { sys::spawn_window_list() } else { None };
    // The windows listed before the grab, else the compositor's, else listed now.
    let window_list = |early: Option<Vec<WindowInfo>>, compositor: Option<sys::WindowList>, infos: &[MonitorInfo]| match early {
        Some(early) => early,
        None if list_windows => compositor.and_then(|l| l.collect(infos)).unwrap_or_else(windows),
        None => Vec::new(),
    };
    if let Some(desktop) = sys::try_direct_wayland_desktop(include_cursor, want_bgra) {
        let mut infos = desktop.monitors;
        let shots = desktop.images;
        let logical = desktop.logical;
        let raw_pointer = desktop.raw_pointer;
        let early = (list_windows && compositor_windows.is_none()).then(windows);
        profile::mark("capture: monitors grabbed (direct)");
        adopt_captured_sizes(&mut infos, &shots);
        let pointer = sys::wayland_pointer_to_desktop(raw_pointer, &logical, &infos);
        let bounds = infos.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b)).context("no monitors")?;
        let windows = window_list(early, compositor_windows, &infos);
        let captured_dims = (shots.len() == 1).then(|| shots[0].dimensions());
        let image = compose(bounds, &infos, shots);
        let bgra = retain_matching_bgra(desktop.bgra, captured_dims, image.dimensions());
        profile::mark("capture: composed");
        return Ok(Screenshot { image, bgra, origin: (bounds.x, bounds.y), monitors: infos, windows, pointer });
    }
    let early = (list_windows && compositor_windows.is_none()).then(windows);
    let Listed { xcap: list, mut infos } = list_monitors()?;
    profile::mark("capture: windows and monitors listed");
    let (shots, pointer) = match (sys::kde_capture(&infos, include_cursor)?, list) {
        (Some(shots), _) => {
            profile::mark("capture: monitors grabbed (KDE)");
            (shots, None)
        }
        (None, Some(list)) => match sys::direct_capture(&infos, include_cursor) {
            Some(direct) => {
                profile::mark("capture: monitors grabbed (direct)");
                (direct.images, direct.pointer)
            }
            None => match sys::portal_capture(&infos)? {
                Some(shots) => {
                    profile::mark("capture: monitors grabbed (portal)");
                    (shots, None)
                }
                None => {
                    let shots = sys::grab_monitors(&list, &infos)?;
                    profile::mark("capture: monitors grabbed (xcap)");
                    (shots, None)
                }
            },
        },
        // No xcap list (no X server, #1423): the compositor is the only source, or the capture fails saying why.
        (None, None) => match sys::direct_capture_required(&infos, include_cursor) {
            Ok(direct) => {
                profile::mark("capture: monitors grabbed (direct, no xcap)");
                (direct.images, direct.pointer)
            }
            // The portal needs no X server either.
            Err(error) => match sys::portal_capture(&infos)? {
                Some(shots) => (shots, None),
                None => return Err(error),
            },
        },
    };
    adopt_captured_sizes(&mut infos, &shots);
    let bounds = infos.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b)).context("no monitors")?;
    let windows = window_list(early, compositor_windows, &infos);
    let image = compose(bounds, &infos, shots);
    profile::mark("capture: composed");
    Ok(Screenshot { image, bgra: None, origin: (bounds.x, bounds.y), monitors: infos, windows, pointer })
}

/// Whether a capture can take long enough to freeze the thread it runs on: on Wayland it may go through the desktop
/// portal, which takes a second or more on GNOME and may first ask the user. Callers keep it off the UI thread then.
pub fn capture_may_wait() -> bool {
    sys::wayland_display()
}

/// The virtual screen `bounds` from one image per monitor (`shots[i]` for `infos[i]`), resized to its bounds where
/// needed. A single monitor whose image already covers the whole virtual screen is moved in, not copied.
fn compose(bounds: PixelRect, infos: &[MonitorInfo], mut shots: Vec<RgbaImage>) -> RgbaImage {
    let fits = |info: &MonitorInfo, shot: &RgbaImage| shot.width() == info.bounds.width && shot.height() == info.bounds.height;
    for (info, shot) in infos.iter().zip(&mut shots) {
        if !fits(info, shot) {
            *shot = resize::triangle(shot, info.bounds.width, info.bounds.height);
        }
    }
    if let [info] = infos
        && shots.len() == 1
        && info.bounds == bounds
        && let Some(only) = shots.pop()
    {
        return only;
    }
    let parts: Vec<(&RgbaImage, i64, i64)> = infos
        .iter()
        .zip(&shots)
        .map(|(info, shot)| (shot, (info.bounds.x - bounds.x) as i64, (info.bounds.y - bounds.y) as i64))
        .collect();
    let mut image = RgbaImage::new(bounds.width, bounds.height);
    paste_all(&mut image, &parts);
    image
}

/// Pastes each `(image, x, y)` of `parts` into `canvas` in order, like `image::imageops::replace` one after another
/// (later parts cover earlier ones, pixels outside the canvas are dropped), but a row at a time and in horizontal
/// bands of the canvas on several threads.
fn paste_all(canvas: &mut RgbaImage, parts: &[(&RgbaImage, i64, i64)]) {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    if width == 0 || height == 0 {
        return;
    }
    let stride = width * 4;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8).min(height);
    let band_rows = height.div_ceil(threads);
    let paste_band = |band: &mut [u8], top: usize| {
        for &(part, x, y) in parts {
            paste_rows(band, top as i64, width as i64, part, x, y);
        }
    };
    let raw: &mut [u8] = canvas;
    if threads == 1 {
        paste_band(raw, 0);
        return;
    }
    std::thread::scope(|s| {
        for (i, band) in raw.chunks_mut(band_rows * stride).enumerate() {
            s.spawn(move || paste_band(band, i * band_rows));
        }
    });
}

/// Copies the rows of `part` placed at `(x, y)` that fall in `band`: the canvas rows from `top`, `width` pixels wide.
fn paste_rows(band: &mut [u8], top: i64, width: i64, part: &RgbaImage, x: i64, y: i64) {
    let stride = width as usize * 4;
    let rows = (band.len() / stride) as i64;
    let (part_w, part_h) = (part.width() as i64, part.height() as i64);
    let (x0, x1) = (x.max(0), (x + part_w).min(width));
    let (y0, y1) = (y.max(top), (y + part_h).min(top + rows));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let len = (x1 - x0) as usize * 4;
    let src = part.as_raw();
    let src_stride = part_w as usize * 4;
    for row in y0..y1 {
        let from = (row - y) as usize * src_stride + (x0 - x) as usize * 4;
        let to = (row - top) as usize * stride + x0 as usize * 4;
        band[to..to + len].copy_from_slice(&src[from..from + len]);
    }
}

/// Captures one desktop rectangle, without the cursor (`Screenshot.CaptureRectangle`). Parts outside every monitor
/// stay transparent.
///
/// Windows captures only the monitors the rectangle crosses, each with xcap's region capture (GDI `BitBlt`, like
/// ShareX). Elsewhere xcap's region coordinates are logical, so the rectangle is cropped out of a full capture.
pub fn capture_rect(rect: PixelRect) -> Result<RgbaImage> {
    capture_rect_with_cursor(rect, false)
}

/// [`capture_rect`], with the cursor in the pixels where the compositor draws it (see [`capture_all_with_cursor`]).
pub fn capture_rect_with_cursor(rect: PixelRect, include_cursor: bool) -> Result<RgbaImage> {
    anyhow::ensure!(rect.width > 0 && rect.height > 0, "empty capture rectangle");
    if cfg!(target_os = "windows") {
        // One listing for both: two could differ when a monitor is plugged in or out between them, and the zip below
        // would pair a monitor with another's bounds.
        let Listed { xcap, infos } = list_monitors()?;
        let list = xcap.context("listing monitors")?;
        let mut image = RgbaImage::new(rect.width, rect.height);
        for (m, info) in list.iter().zip(infos.iter()) {
            let Some(part) = info.bounds.intersect(&rect) else { continue };
            let shot = m
                .capture_region((part.x - info.bounds.x) as u32, (part.y - info.bounds.y) as u32, part.width, part.height)
                .with_context(|| format!("capturing a region of {}", info.name))?;
            image::imageops::replace(&mut image, &shot, (part.x - rect.x) as i64, (part.y - rect.y) as i64);
        }
        Ok(image)
    } else {
        // The same `rect`-sized image as on Windows, with the parts outside the screen left transparent: callers place
        // the cursor and the HDR merge by `rect`'s origin.
        let screenshot = capture_all_impl(include_cursor, false, false)?;
        let part = rect.intersect(&screenshot.bounds()).context("the rectangle is outside every monitor")?;
        let shot = screenshot.crop(part).context("the rectangle is outside every monitor")?;
        if part == rect {
            return Ok(shot);
        }
        let mut image = RgbaImage::new(rect.width, rect.height);
        image::imageops::replace(&mut image, &shot, (part.x - rect.x) as i64, (part.y - rect.y) as i64);
        Ok(image)
    }
}

/// The active (foreground) window and its client area, for `ActiveWindow` captures.
pub fn active_window() -> Option<(WindowInfo, PixelRect)> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::foreground_window()
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(window) = sys::compositor_active_window() {
            return window;
        }
        // On macOS only an app's window can be the active one: the Dock and the menu bar belong to the active app
        // when it is the Dock, and are not windows to capture (#1500).
        let app_windows = sys::app_window_ids();
        let w = xcap::Window::all().ok()?.into_iter().filter(|w| is_app_window(w, app_windows.as_ref())).find(|w| w.is_focused().unwrap_or(false))?;
        // In desktop pixels like the window list's: on macOS xcap gives points (a Retina window came out at half size,
        // from the wrong corner).
        let mut window = xcap_window_info(&w, xcap_window_scale())?;
        sys::window_rects(&mut [&mut window.bounds]);
        let bounds = window.bounds;
        Some((window, bounds))
    }
}

/// `WindowsList.GetVisibleWindowsList`, for the Capture > Window menu: top-level windows with a title, topmost first,
/// minimized ones included.
pub fn visible_windows() -> Vec<WindowInfo> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::visible_windows()
    }
    #[cfg(not(target_os = "windows"))]
    {
        all_windows().into_iter().filter(|w| !w.title.trim().is_empty()).collect()
    }
}

/// A window's frame bounds and client area by its native handle ([`WindowInfo::handle`]), `None` when it is gone.
pub fn window_by_handle(handle: u64) -> Option<(WindowInfo, PixelRect)> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::window_info(handle)
    }
    #[cfg(not(target_os = "windows"))]
    {
        all_windows().into_iter().find(|w| w.handle == handle).map(|w| {
            let bounds = w.bounds;
            (w, bounds)
        })
    }
}

/// Whether a window is there, visible and not minimized (elsewhere than on Windows, whether it is listed).
pub fn is_window_shown(handle: u64) -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::is_shown(handle)
    }
    #[cfg(not(target_os = "windows"))]
    {
        window_by_handle(handle).is_some()
    }
}

/// `NativeMethods.SearchWindow`: the handle of the window titled `title`, else of the first window whose title
/// contains it, ignoring case.
pub fn find_window(title: &str) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::find_window(title)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let list = all_windows();
        title_index(list.iter().map(|w| w.title.as_str()), title).map(|i| list[i].handle)
    }
}

/// Which of `titles` a window search for `title` finds: the same title, else the first that contains it, ignoring case
/// in both, as `FindWindow` does on Windows.
#[cfg(any(not(target_os = "windows"), test))]
fn title_index<'a>(titles: impl Iterator<Item = &'a str>, title: &str) -> Option<usize> {
    let needle = title.to_lowercase();
    let titles: Vec<String> = titles.map(str::to_lowercase).collect();
    titles.iter().position(|t| *t == needle).or_else(|| titles.iter().position(|t| !t.is_empty() && t.contains(&needle)))
}

/// Whether the desktop's icons are showing (`DesktopIconManager.AreDesktopIconsVisible`). Windows only: elsewhere
/// there are none to hide, as in C#, and this is false.
pub fn desktop_icons_visible() -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::desktop_icons::visible()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Shows or hides the desktop's icons (`DesktopIconManager.SetDesktopIconsVisibility`); whether there was a desktop to
/// do it on. Windows only.
pub fn set_desktop_icons_visible(show: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::desktop_icons::set_visible(show)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = show;
        false
    }
}

/// Restores a minimized window and brings it to the front (`CaptureWindow.Execute`). Returns (was minimized, was
/// active), which say how long to wait before capturing it; `(false, true)` where windows cannot be raised.
pub fn restore_and_activate_window(handle: u64) -> (bool, bool) {
    #[cfg(target_os = "windows")]
    {
        sys::windows::restore_and_activate(handle)
    }
    #[cfg(target_os = "macos")]
    {
        // Its app comes forward so the window looks active; [`window_content`] draws the window whatever covers it.
        match window_by_handle(handle) {
            Some((window, _)) => (false, sys::macos::input::activate_app_for_capture(&window)),
            None => (false, true),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        // Hyprland: focus it, which also shows its workspace. Elsewhere there is nothing to do.
        (false, sys::compositor_activate(handle).unwrap_or(true))
    }
}

/// Whether the compositor supports focusing one of this process's own windows by exact title over IPC (Hyprland only).
pub fn hyprland_focus_available() -> bool {
    sys::hyprland_focus_available()
}

/// Focuses a mapped window owned by this process with the exact non-empty `title` over Hyprland IPC, switching to its
/// workspace when needed. Returns `false` outside Hyprland, when no window matches, or when the IPC call fails.
pub fn focus_own_window_by_title(title: &str) -> bool {
    sys::focus_own_window_by_title(title)
}

/// Like [`focus_own_window_by_title`], also accepting the main window's ` - <percentage>%` upload progress suffix.
pub fn focus_own_main_window_by_title(base_title: &str) -> bool {
    sys::focus_own_main_window_by_title(base_title)
}

/// `rect` (desktop pixels) as the screen would show it with the window `handle` in front (#1789): the window with its
/// sheets, popovers and menus and its shadow, over what is below it, opaque, without the cursor, at `rect`'s size.
/// macOS only, where the Window Server keeps each window's image, so a window covered by another app's is still
/// captured whole. `None` elsewhere, where the window is captured from the screen once [`restore_and_activate_window`]
/// has brought it to the front, as ShareX does, or when the images can't be made.
pub fn window_content(handle: u64, rect: PixelRect) -> Option<RgbaImage> {
    #[cfg(target_os = "macos")]
    {
        let (id, scale) = (u32::try_from(handle).ok()?, max_monitor_scale());
        let window = sys::macos_capture::window_image(id, rect, scale, true)?;
        let mut image = sys::macos_capture::below_window_image(id, rect, scale)?;
        image::imageops::overlay(&mut image, &window, 0, 0);
        Some(image)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (handle, rect);
        None
    }
}

/// Turns the foreground window's always-on-top state over (`MakeActiveWindowTopMost`). Returns whether it did.
pub fn toggle_foreground_topmost() -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::toggle_foreground_topmost()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// The pointer position in desktop pixels, where the platform allows reading it: Windows, X11 sessions and macOS. `None`
/// on Wayland, which has no global pointer (a layer-shell overlay learns it as the pointer enters).
pub fn cursor_position() -> Option<(i32, i32)> {
    sys::cursor_position()
}

/// The pointer position as [`cursor_position`] has it, with the mouse buttons that are down: 1 the left, 2 the right and
/// 4 the middle one.
pub fn pointer_state() -> Option<((i32, i32), u8)> {
    sys::pointer_state()
}

/// Moves the pointer to a desktop pixel, where the platform allows it: only Windows so far.
pub fn set_cursor_position(x: i32, y: i32) -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::set_cursor_position(x, y)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (x, y);
        false
    }
}

/// Moves the pointer by desktop pixels from where it is, where the platform allows it (the arrow keys of Region Capture
/// and the Image Editor).
pub fn move_cursor_by(dx: i32, dy: i32) -> bool {
    cursor_position().is_some_and(|(x, y)| set_cursor_position(x + dx, y + dy))
}

/// Draws `cursor` (straight alpha) over `image` with its top left at (`x`, `y`) in `image`'s pixels, source over
/// destination in whole numbers, as `DrawIcon`/`DrawIconEx` do in ShareX's `CursorData.DrawCursor`: an opaque capture
/// stays opaque at the cursor's soft edges (`image::imageops::overlay` blends in floats and can leave 254 there).
pub fn draw_cursor(image: &mut RgbaImage, cursor: &RgbaImage, x: i64, y: i64) {
    let (w, h) = (image.width() as i64, image.height() as i64);
    for (cx, cy, src) in cursor.enumerate_pixels() {
        let (ix, iy) = (x + cx as i64, y + cy as i64);
        if ix < 0 || iy < 0 || ix >= w || iy >= h {
            continue;
        }
        let sa = src[3] as u32;
        if sa == 0 {
            continue;
        }
        let dst = image.get_pixel_mut(ix as u32, iy as u32);
        let da = dst[3] as u32;
        // Destination alpha left after the source covers it, times 255.
        let rest = da * (255 - sa);
        let out_a = sa * 255 + rest; // times 255
        if out_a == 0 {
            continue;
        }
        for i in 0..3 {
            let v = (src[i] as u32 * sa * 255 + dst[i] as u32 * rest + out_a / 2) / out_a;
            dst[i] = v.min(255) as u8;
        }
        dst[3] = ((out_a + 127) / 255).min(255) as u8;
    }
}

/// The visible mouse cursor as an image and the desktop pixel its top left goes to (Windows, X11 through XFixes,
/// #1594, and macOS through `NSCursor`). `screenshot` supplies the pixels under it, which the inverting parts of
/// monochrome cursors (the text cursor) are drawn over on Windows. `None` in a Wayland session, where `wlr-screencopy`
/// draws the cursor into the pixels instead ([`capture_all_with_cursor`]).
pub fn cursor_image(screenshot: Option<&Screenshot>) -> Option<(RgbaImage, (i32, i32))> {
    #[cfg(target_os = "windows")]
    {
        let background = |x: i32, y: i32| -> Option<[u8; 3]> {
            let s = screenshot?;
            let (ix, iy) = (x - s.origin.0, y - s.origin.1);
            (ix >= 0 && iy >= 0 && (ix as u32) < s.image.width() && (iy as u32) < s.image.height()).then(|| {
                let p = s.image.get_pixel(ix as u32, iy as u32).0;
                [p[0], p[1], p[2]]
            })
        };
        sys::windows::cursor_image(&background)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = screenshot;
        sys::linux::x11::cursor::cursor_image()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = screenshot;
        sys::macos::cursor::cursor_image()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = screenshot;
        None
    }
}

/// How [`capture_window_transparent`] captures (the task's capture settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentOptions {
    /// `CaptureShadow`: the window's shadow is captured too, unless it is maximized.
    pub shadow: bool,
    /// `CaptureShadowOffset`: how far around the window the shadow is looked for.
    pub shadow_offset: i32,
    /// `CaptureCursor`: the cursor is drawn in.
    pub cursor: bool,
    /// `AutoHideTaskbar`: the taskbar is hidden while it overlaps the capture.
    pub auto_hide_taskbar: bool,
    /// `HDRScreenshotColorCorrection`: each capture is corrected on HDR displays ([`correct_hdr`]).
    pub hdr: bool,
}

/// The taskbar hidden while it overlaps a capture, shown again when dropped (`AutoHideTaskbar`, Windows; elsewhere
/// nothing is hidden).
pub struct TaskbarHidden(bool);

impl TaskbarHidden {
    /// Hides the taskbar when it overlaps `rect`.
    pub fn over(rect: PixelRect) -> TaskbarHidden {
        #[cfg(target_os = "windows")]
        {
            TaskbarHidden(sys::windows::hide_taskbar_if_intersects(rect))
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = rect;
            TaskbarHidden(false)
        }
    }

    /// Whether the taskbar was hidden.
    pub fn hidden(&self) -> bool {
        self.0
    }
}

impl Drop for TaskbarHidden {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if self.0 {
            sys::windows::show_taskbar();
        }
    }
}

/// `Screenshot.CaptureWindowTransparent`: the window with its rounded corners (and its shadow) transparent, captured
/// over a background that turns white, black and white again under it ([`transparent`]). When the background can't be
/// put under the window, the window is captured plainly; when the two white captures differ (the window changed
/// meanwhile), the last one is used as it is, opaque. On macOS the Window Server's own image of the window gives the
/// same without a background (#1794). `None` where the system can't do it (Linux), for the caller to capture the window
/// plainly.
pub fn capture_window_transparent(handle: u64, options: &TransparentOptions) -> Result<Option<RgbaImage>> {
    capture_window_transparent_core(handle, None, options)
}

/// `Screenshot.CaptureWindowTransparent(handle, windowImage, windowRectangle)`: the rounded corners (and the shadow) of
/// a window that Region Capture captured whole, from the live screen, around the pixels of `window_image` (the region's
/// image, annotations included), taken at `window_rect`. `None` when that can't be done: the window moved or changed
/// size since, the background couldn't go under it, or it changed between the captures; the caller keeps its image.
/// The cursor is never drawn (the region's image has it when it should).
pub fn capture_window_transparent_over(handle: u64, window_image: &RgbaImage, window_rect: PixelRect, options: &TransparentOptions) -> Result<Option<RgbaImage>> {
    capture_window_transparent_core(handle, Some((window_image, window_rect)), &TransparentOptions { cursor: false, ..*options })
}

/// Whether `handle` is a top-level window, not a control in one (`IsWindow` of a Region Capture candidate).
pub fn is_top_level_window(handle: u64) -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::input::is_top_level(handle)
    }
    #[cfg(not(target_os = "windows"))]
    {
        handle != 0
    }
}

fn capture_window_transparent_core(handle: u64, window_image: Option<(&RgbaImage, PixelRect)>, options: &TransparentOptions) -> Result<Option<RgbaImage>> {
    #[cfg(target_os = "windows")]
    {
        let Some((window, _)) = window_by_handle(handle) else { anyhow::bail!("the window is gone") };
        if let Some((image, rect)) = window_image
            && (window.bounds != rect || image.dimensions() != (rect.width, rect.height))
        {
            log::debug!("transparent capture skipped: the window rectangle changed");
            return Ok(None);
        }
        let shadow = options.shadow && !sys::windows::transparent::is_maximized(handle);
        let screens: Vec<PixelRect> = monitors()?.iter().map(|m| m.bounds).collect();
        let rect = transparent::capture_rect(window.bounds, shadow, options.shadow_offset, &screens);
        let taskbar = options.auto_hide_taskbar.then(|| TaskbarHidden::over(rect));
        // `CaptureRectangleNative`, with the HDR correction when asked for.
        let capture = |r: PixelRect| -> Result<RgbaImage> {
            let mut image = capture_rect(r)?;
            if options.hdr {
                correct_hdr(&mut image, (r.x, r.y));
            }
            Ok(image)
        };
        let captured = sys::windows::transparent::capture_over_backgrounds(handle, rect, &capture)?;
        drop(taskbar);
        let (mut image, transparent) = match captured {
            None if window_image.is_some() => return Ok(None),
            None => (capture(window.bounds)?, false),
            Some([white, black, white2]) if white == white2 => match transparent::create_transparent_image(&white, &black) {
                Some(image) => (image, true),
                None if window_image.is_some() => return Ok(None),
                None => (white2, false),
            },
            Some(_) if window_image.is_some() => {
                log::debug!("transparent capture skipped: the window changed between the captures");
                return Ok(None);
            }
            Some([_, _, white2]) => {
                log::debug!("transparent capture failed: the window changed between the captures");
                (white2, false)
            }
        };
        if let Some((source, _)) = window_image {
            transparent::copy_opaque_pixels(source, &mut image, (window.bounds.x - rect.x, window.bounds.y - rect.y));
        }
        // The plain fallback is the window's own rectangle; the others are the whole capture rectangle.
        let origin = if image.dimensions() == (rect.width, rect.height) { (rect.x, rect.y) } else { (window.bounds.x, window.bounds.y) };
        if options.cursor
            && let Some((cursor, (x, y))) = cursor_image(None)
        {
            draw_cursor(&mut image, &cursor, (x - origin.0) as i64, (y - origin.1) as i64);
        }
        if transparent {
            image = transparent::auto_crop(image);
            if !options.shadow {
                transparent::trim_shadow(&mut image, sys::windows::transparent::is_windows_11());
            }
        }
        Ok(Some(image))
    }
    #[cfg(target_os = "macos")]
    {
        // The Window Server's own image of the window (#1794): its rounded corners and, with Capture shadow, its shadow
        // come with their alpha, with no background to put under it.
        let Some((window, _)) = window_by_handle(handle) else { anyhow::bail!("the window is gone") };
        if let Some((image, rect)) = window_image
            && (window.bounds != rect || image.dimensions() != (rect.width, rect.height))
        {
            log::debug!("transparent capture skipped: the window rectangle changed");
            return Ok(None);
        }
        let scale = max_monitor_scale();
        let screens: Vec<PixelRect> = monitors()?.iter().map(|m| m.bounds).collect();
        // Capture shadow offset is how far ShareX looks for the shadow on Windows; macOS's shadows reach further.
        let margin = options.shadow_offset.max(sys::macos_capture::shadow_margin(scale));
        let rect = transparent::capture_rect(window.bounds, options.shadow, margin, &screens);
        let Some(handle) = u32::try_from(handle).ok() else { return Ok(None) };
        let Some(mut image) = sys::macos_capture::window_image(handle, rect, scale, options.shadow) else {
            log::debug!("transparent capture failed: no image of the window");
            return Ok(None);
        };
        if let Some((source, _)) = window_image {
            transparent::copy_opaque_pixels(source, &mut image, (window.bounds.x - rect.x, window.bounds.y - rect.y));
        }
        if options.cursor
            && let Some((cursor, (x, y))) = cursor_image(None)
        {
            draw_cursor(&mut image, &cursor, (x - rect.x) as i64, (y - rect.y) as i64);
        }
        Ok(Some(transparent::auto_crop(image)))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (handle, window_image, options);
        Ok(None)
    }
}

/// Keeps the pointer inside `rect` (desktop pixels) until called with `None` (`Helpers.LockCursorToWindow`, Windows).
pub fn clip_cursor(rect: Option<PixelRect>) -> bool {
    #[cfg(target_os = "windows")]
    {
        sys::windows::clip_cursor(rect.map(|r| (r.x, r.y, r.width as i32, r.height as i32)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = rect;
        false
    }
}

impl Screenshot {
    /// The part of the screenshot on one monitor, for active monitor mode.
    pub fn restrict_to(&self, monitor: usize) -> Option<Screenshot> {
        let m = self.monitors.get(monitor)?.clone();
        let image = self.crop(m.bounds)?;
        Some(Screenshot { image, bgra: None, origin: (m.bounds.x, m.bounds.y), monitors: vec![m], windows: self.windows.clone(), pointer: self.pointer })
    }
}

/// The name of a process for file name patterns (`%pn`): the executable's name without its folder, as .NET's
/// `Process.ProcessName` gives it. Empty when the process is gone or can't be read.
pub fn process_name(pid: u32) -> String {
    #[cfg(target_os = "windows")]
    {
        sys::windows::process_name(pid)
    }
    #[cfg(target_os = "linux")]
    {
        sys::linux::process_name::process_name(pid)
    }
    #[cfg(target_os = "macos")]
    {
        sys::macos::process_name::process_name(pid)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        String::new()
    }
}

/// A system cursor by its `IDC_*` id (32512 is the arrow), for the editor's Cursor tool. Windows only.
pub fn system_cursor_image(id: u32) -> Option<RgbaImage> {
    #[cfg(target_os = "windows")]
    {
        sys::windows::system_cursor_image(id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = id;
        None
    }
}

/// How the desktop shows its wallpaper (`DesktopWallpaperLayout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallpaperLayout {
    /// Scaled to cover the screen, centered, cut where it overflows.
    #[default]
    Fill,
    /// Scaled to fit inside the screen, centered.
    Fit,
    /// Scaled to the screen's width and height, ignoring its aspect ratio.
    Stretch,
    /// At its own size, centered.
    Center,
    /// At its own size, repeated from the top-left corner.
    Tile,
    /// One picture across all screens.
    Span,
}

/// The desktop wallpaper (`DesktopWallpaperInfo`): its image file and how the desktop lays it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopWallpaper {
    pub path: std::path::PathBuf,
    pub layout: WallpaperLayout,
}

/// The desktop wallpaper (`IDesktopWallpaperService.TryGetDesktopWallpaper`), where the platform lets it be read:
/// on Windows the system's wallpaper file, always laid out as Fill; on Linux the running desktop's setting (GNOME,
/// Cinnamon, MATE, Xfce, KDE Plasma, LXQt, LXDE), with a JPEG XL file converted to PNG; on macOS the main
/// screen's picture and its placement, with one in HEIC converted to PNG. On Linux and macOS this runs command-line tools,
/// so it can take a moment.
pub fn desktop_wallpaper() -> Option<DesktopWallpaper> {
    sys::desktop_wallpaper()
}

/// Whether [`desktop_wallpaper`] can work on this platform (`IsSupported`), so the wallpaper background is offered.
/// On Linux it asks once which desktops' settings can be read and remembers the answer.
pub fn desktop_wallpaper_supported() -> bool {
    sys::desktop_wallpaper_supported()
}

/// Starts looking the wallpaper up on a thread of its own where the lookup is slow (Linux and macOS), so a wallpaper
/// that has to be converted is ready when it is picked (`StartDesktopWallpaperPrewarm`). There [`desktop_wallpaper`]
/// then answers with the last lookup at once and looks up again in the background for the next call.
pub fn prewarm_desktop_wallpaper() {
    sys::prewarm_desktop_wallpaper()
}

/// HDR screenshot colour correction (`HDRScreenshotColorCorrection`): the parts of `image` (whose top left pixel is at
/// `origin` on the desktop) on HDR displays are redone from those displays' own frames, so bright content is
/// tone-mapped instead of clipped and SDR content has its real brightness ([`hdr`]). Whether anything was corrected;
/// nothing is on SDR displays and on Linux (Windows and macOS, as in ShareX on Windows).
pub fn correct_hdr(image: &mut RgbaImage, origin: (i32, i32)) -> bool {
    if image.width() == 0 || image.height() == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        sys::windows::hdr::correct(image, origin)
    }
    #[cfg(target_os = "macos")]
    {
        let rect = PixelRect { x: origin.0, y: origin.1, width: image.width(), height: image.height() };
        let outputs = sys::macos::hdr_capture::corrected_outputs(rect);
        for output in &outputs {
            hdr::merge(image, rect, output);
        }
        !outputs.is_empty()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = origin;
        false
    }
}

impl Screenshot {
    /// [`correct_hdr`] on the whole virtual screen.
    pub fn correct_hdr(&mut self) -> bool {
        let changed = correct_hdr(&mut self.image, self.origin);
        if changed {
            self.bgra = None;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_primary_is_chosen_only_when_nothing_could_say() {
        assert!(primary_unknown(&[None, None]));
        assert!(!primary_unknown(&[Some(false), Some(false)]));
        assert!(!primary_unknown(&[None, Some(true)]));
        assert!(!primary_unknown(&[]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_monitor_at_the_origin_is_the_fallback_primary() {
        let at = |x| MonitorInfo { id: 0, name: String::new(), primary: false, bounds: PixelRect { x, y: 0, width: 100, height: 100 }, scale_factor: 1.0, logical: (0.0, 0.0, 0.0, 0.0) };
        let mut monitors = [at(-100), at(0)];
        sys::mark_primary(&mut monitors);
        assert_eq!(monitors.map(|m| m.primary), [false, true]);
    }

    #[test]
    fn a_window_is_found_by_its_title_in_any_case() {
        let titles = ["", "My notes", "NOTES", "notes and more"];
        let found = |title| title_index(titles.into_iter(), title);
        // The same title wins over an earlier one that only contains it.
        assert_eq!(found("notes"), Some(2));
        assert_eq!(found("And More"), Some(3));
        assert_eq!(found("other"), None);
    }

    #[test]
    fn a_cursor_keeps_an_opaque_capture_opaque() {
        let mut image = RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
        let mut cursor = RgbaImage::new(3, 1);
        cursor.put_pixel(0, 0, image::Rgba([0, 0, 0, 255]));
        cursor.put_pixel(1, 0, image::Rgba([0, 0, 0, 128]));
        cursor.put_pixel(2, 0, image::Rgba([0, 0, 0, 1]));
        draw_cursor(&mut image, &cursor, 1, 2);
        assert_eq!(image.get_pixel(1, 2).0, [0, 0, 0, 255]);
        assert_eq!(image.get_pixel(2, 2).0, [127, 127, 127, 255]);
        assert_eq!(image.get_pixel(3, 2).0, [254, 254, 254, 255]);
        assert!(image.pixels().all(|p| p[3] == 255));
        // Partly or wholly outside the image: only the pixels inside are drawn, no panic.
        draw_cursor(&mut image, &cursor, -2, 3);
        assert_eq!(image.get_pixel(0, 3).0, [254, 254, 254, 255]);
        assert_eq!(image.get_pixel(1, 3).0, [255, 255, 255, 255]);
        draw_cursor(&mut image, &cursor, -3, 0);
        draw_cursor(&mut image, &cursor, 3, 4);
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }

    #[test]
    fn a_cursor_over_transparent_pixels_is_drawn_as_it_is() {
        let mut image = RgbaImage::new(2, 1);
        image.put_pixel(1, 0, image::Rgba([255, 0, 0, 128]));
        let cursor = RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 255, 128]));
        draw_cursor(&mut image, &cursor, 0, 0);
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 255, 128]);
        // Source over a half covered red: alpha 128 + 128 * 127 / 255 = 192, blue weighted 128 against red's 64.
        let p = image.get_pixel(1, 0).0;
        assert_eq!(p[3], 192);
        assert_eq!((p[0], p[2]), (85, 170));
    }

    /// #1423: xcap's Linux monitor list goes through XCB, so with no X server it fails on a Wayland session that
    /// works. Where xcap lists, nothing changes; where it can't and a compositor can be reached, the outputs are the
    /// list; with neither, xcap's own error is the answer.
    #[test]
    fn the_monitor_list_comes_from_xcap_unless_it_fails_on_wayland() {
        assert_eq!(monitor_source(true, false), MonitorSource::Xcap);
        // Wayland with Xwayland: xcap lists, so the output is the same as before.
        assert_eq!(monitor_source(true, true), MonitorSource::Xcap);
        // Wayland without Xwayland.
        assert_eq!(monitor_source(false, true), MonitorSource::WaylandOutputs);
        // X11 (or any other system) where xcap fails: the xcap error stands.
        assert_eq!(monitor_source(false, false), MonitorSource::XcapError);
    }

    fn noise(width: u32, height: u32, seed: u32) -> RgbaImage {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        RgbaImage::from_fn(width, height, |_, _| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            image::Rgba(state.to_le_bytes())
        })
    }

    #[test]
    fn paste_all_matches_imageops_replace() {
        let parts = [(noise(40, 30, 1), 0, 0), (noise(25, 50, 2), 30, -10), (noise(17, 9, 3), -5, 25), (noise(8, 8, 4), 100, 100), (noise(64, 3, 5), -12, 71)];
        let mut expected = noise(53, 77, 9);
        for (part, x, y) in &parts {
            image::imageops::replace(&mut expected, part, *x, *y);
        }
        let mut canvas = noise(53, 77, 9);
        let refs: Vec<(&RgbaImage, i64, i64)> = parts.iter().map(|(p, x, y)| (p, *x, *y)).collect();
        paste_all(&mut canvas, &refs);
        assert_eq!(canvas, expected);
    }

    #[test]
    fn compose_places_and_resizes_monitors() {
        let infos = [
            MonitorInfo { id: 0, name: "a".into(), primary: true, bounds: PixelRect { x: -20, y: 0, width: 20, height: 10 }, scale_factor: 1.0, logical: (0.0, 0.0, 0.0, 0.0) },
            MonitorInfo { id: 0, name: "b".into(), primary: false, bounds: PixelRect { x: 0, y: -4, width: 16, height: 12 }, scale_factor: 1.0, logical: (0.0, 0.0, 0.0, 0.0) },
        ];
        let shots = vec![noise(20, 10, 1), noise(8, 6, 2)];
        let bounds = infos[0].bounds.union(&infos[1].bounds);
        let mut expected = RgbaImage::new(bounds.width, bounds.height);
        image::imageops::replace(&mut expected, &shots[0], 0, 4);
        let resized = image::imageops::resize(&shots[1], 16, 12, image::imageops::FilterType::Triangle);
        image::imageops::replace(&mut expected, &resized, 20, 0);
        assert_eq!(compose(bounds, &infos, shots), expected);
    }

    #[test]
    fn rect_math() {
        let a = PixelRect { x: 0, y: 0, width: 100, height: 50 };
        let b = PixelRect { x: 50, y: 25, width: 100, height: 50 };
        assert_eq!(a.intersect(&b), Some(PixelRect { x: 50, y: 25, width: 50, height: 25 }));
        assert_eq!(a.union(&b), PixelRect { x: 0, y: 0, width: 150, height: 75 });
        assert!(a.contains(99, 49));
        assert!(!a.contains(100, 0));
    }

    #[test]
    fn monitor_geometry_recovers_physical_pixels_on_linux() {
        // 3840x2160 at 1.25x: xcap returns 3072x1728 logical while capture_image returns 3840x2160 physical.
        let (bounds, logical) = monitor_geometry("linux", (0, 0, 3072, 1728), 1.25, 1.25);
        assert_eq!(bounds, PixelRect { x: 0, y: 0, width: 3840, height: 2160 });
        assert_eq!(logical, (0.0, 0.0, 3072.0, 1728.0));

        // Second monitor to the right: xcap divides both origin and size by scale.
        let (bounds, logical) = monitor_geometry("linux", (3072, 0, 1536, 864), 1.25, 1.25);
        assert_eq!(bounds, PixelRect { x: 3840, y: 0, width: 1920, height: 1080 });
        assert_eq!(logical, (3072.0, 0.0, 1536.0, 864.0));

        // Windows: xcap already reports physical pixels; logical divides by scale.
        let (bounds, logical) = monitor_geometry("windows", (0, 0, 3840, 2160), 1.25, 1.25);
        assert_eq!(bounds, PixelRect { x: 0, y: 0, width: 3840, height: 2160 });
        assert_eq!(logical, (0.0, 0.0, 3072.0, 1728.0));

        // macOS: xcap reports logical points; bounds scale by max_scale across monitors.
        let (bounds, logical) = monitor_geometry("macos", (1512, 0, 1920, 1080), 1.0, 2.0);
        assert_eq!(bounds, PixelRect { x: 3024, y: 0, width: 3840, height: 2160 });
        assert_eq!(logical, (1512.0, 0.0, 1920.0, 1080.0));

        // Degenerate zero/non-finite scale falls back safely to 1.0 instead of dividing by zero.
        let (bounds, logical) = monitor_geometry("linux", (0, 0, 1920, 1080), 0.0, 0.0);
        assert_eq!(bounds, PixelRect { x: 0, y: 0, width: 1920, height: 1080 });
        assert_eq!(logical, (0.0, 0.0, 1920.0, 1080.0));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn xcap_window_rects_scale_into_desktop_pixels() {
        // A 1800x1064-point window at (0, 39) on a 2x Mac covers 3600x2128 pixels from (0, 78): read as pixels it was
        // the screen's top-left quarter, menu bar included.
        assert_eq!(xcap_window_rect((0, 39, 1800, 1064), 2.0), PixelRect { x: 0, y: 78, width: 3600, height: 2128 });
        // A window on a monitor left of the main one, at a fractional scale.
        assert_eq!(xcap_window_rect((-1511, 101, 801, 601), 1.5), PixelRect { x: -2267, y: 152, width: 1202, height: 902 });
        // Scale 1 (Linux, or a non-Retina Mac) leaves it as it is.
        assert_eq!(xcap_window_rect((10, 20, 300, 200), 1.0), PixelRect { x: 10, y: 20, width: 300, height: 200 });
    }

    #[test]
    fn linux_adopts_captured_dimensions_to_avoid_fractional_truncation_resize() {
        // 2560 at 1.5x: xcap says 1706, which is 2559 back in pixels.
        assert!(should_adopt_captured_size("linux", (2559, 1440), (2560, 1440), 1.5));
        assert!(!should_adopt_captured_size("linux", (2559, 1440), (0, 1440), 1.5));
        assert!(!should_adopt_captured_size("windows", (2560, 1440), (2560, 1440), 1.0));
        assert!(!should_adopt_captured_size("macos", (2560, 1440), (2560, 1440), 2.0));
        // Mixed-scale Wayland: a 1920 x 1080 output at 1.0 reported at 1.25 is 2400 x 1350 in bounds; its real
        // image is resized, not adopted (#544).
        assert!(!should_adopt_captured_size("linux", (2400, 1350), (1920, 1080), 1.25));
    }

    fn monitor(logical: (f32, f32, f32, f32), bounds: PixelRect) -> MonitorInfo {
        MonitorInfo { id: 0, name: String::new(), primary: false, bounds, scale_factor: 1.5, logical }
    }

    /// Two 2560 x 1440 monitors side by side at 1.5x: xcap says 1706 wide, so the second starts at round(1706 * 1.5)
    /// = 2559 while the first is captured 2560 wide (#544).
    #[test]
    fn touching_monitors_are_closed_up_by_a_pixel_or_two() {
        let mut infos = vec![
            monitor((1706.0, 0.0, 1706.0, 960.0), PixelRect { x: 2559, y: 0, width: 2560, height: 1440 }),
            monitor((0.0, 0.0, 1706.0, 960.0), PixelRect { x: 0, y: 0, width: 2560, height: 1440 }),
            // Below the first, a pixel short.
            monitor((0.0, 960.0, 1706.0, 960.0), PixelRect { x: 0, y: 1439, width: 2560, height: 1440 }),
            // Far away, not touching: left alone.
            monitor((5000.0, 0.0, 100.0, 100.0), PixelRect { x: 7500, y: 0, width: 150, height: 150 }),
        ];
        close_monitor_gaps(&mut infos);
        assert_eq!((infos[0].bounds.x, infos[0].bounds.y), (2560, 0));
        assert_eq!((infos[2].bounds.x, infos[2].bounds.y), (0, 1440));
        assert_eq!((infos[3].bounds.x, infos[3].bounds.y), (7500, 0));
        // A real gap of more than two pixels is the layout's, not rounding: kept.
        let mut apart = vec![
            monitor((0.0, 0.0, 1706.0, 960.0), PixelRect { x: 0, y: 0, width: 2560, height: 1440 }),
            monitor((1706.0, 0.0, 1706.0, 960.0), PixelRect { x: 2570, y: 0, width: 2560, height: 1440 }),
        ];
        close_monitor_gaps(&mut apart);
        assert_eq!(apart[1].bounds.x, 2570);
    }

    #[test]
    fn monitor_pixels_per_point_handles_x11_rounding_and_mixed_scale() {
        let m = |width: u32, logical_width: f32, scale_factor: f32| MonitorInfo {
            id: 0,
            name: String::new(),
            primary: false,
            bounds: PixelRect { x: 0, y: 0, width, height: 100 },
            scale_factor,
            logical: (0.0, 0.0, logical_width, 100.0),
        };
        // X11 at fractional scales where xcap rounds logical width down.
        assert_eq!(m(2560, 1706.0, 1.5).pixels_per_point(), 1.5);
        assert_eq!(m(1366, 1092.0, 1.25).pixels_per_point(), 1.25);
        // Exact integer/fractional match and macOS Retina.
        assert_eq!(m(3000, 2000.0, 1.5).pixels_per_point(), 1.5);
        assert_eq!(m(2880, 1920.0, 1.5).pixels_per_point(), 1.5);
        // macOS 1x display captured next to a 2x Retina display.
        assert_eq!(m(3840, 1920.0, 1.0).pixels_per_point(), 2.0);
        // Mixed-scale Wayland: output at 1.0 scaled to a 2.0 desktop grid.
        assert_eq!(m(1920, 960.0, 1.0).pixels_per_point(), 2.0);
        // Non-positive or non-finite logical width and non-finite scale fall back safely.
        assert_eq!(m(1920, 0.0, 1.5).pixels_per_point(), 1.5);
        assert_eq!(m(1920, 0.0, 0.0).pixels_per_point(), 0.1);
        assert_eq!(m(1920, f32::NAN, 1.5).pixels_per_point(), 1.5);
        assert_eq!(m(1920, f32::INFINITY, 1.5).pixels_per_point(), 1.5);
        assert_eq!(m(1920, 0.0, f32::INFINITY).pixels_per_point(), 0.1);
    }

    #[test]
    fn capture_capability_constants_match_target_platform() {
        let windows = std::env::consts::OS == "windows";
        assert_eq!(CAN_HIDE_TASKBAR, windows);
        assert_eq!(CAN_HIDE_DESKTOP_ICONS, windows);
        assert_eq!(CAN_CORRECT_HDR, windows || std::env::consts::OS == "macos");
    }
}

#[cfg(test)]
mod bgra_retention_tests {
    use super::retain_matching_bgra;

    #[test]
    fn rejects_bgra_when_dimensions_reshape_with_same_byte_len() {
        let bytes = vec![0u8; 4 * 2 * 4];
        assert!(retain_matching_bgra(Some(bytes.clone()), Some((4, 2)), (4, 2)).is_some());
        // Reshaped 4x2 -> 2x4 has the identical byte length (32 bytes) but different dimensions.
        assert!(retain_matching_bgra(Some(bytes.clone()), Some((4, 2)), (2, 4)).is_none());
        assert!(retain_matching_bgra(Some(bytes), None, (4, 2)).is_none());
    }
}
