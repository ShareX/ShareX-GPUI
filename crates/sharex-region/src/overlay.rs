//! The window-system pieces of a full-screen overlay (Region Capture, the Ruler, the Monitor test): which style to
//! open on this OS and session, the layer-shell options, and matching platform monitors to GPUI displays.

use gpui::{point, px, size, Bounds, Pixels, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions};

/// The uuid GPUI gives the Wayland output named `name`: `Uuid::new_v5(NAMESPACE_DNS, name)` (gpui-pre-linux
/// `linux/wayland/display.rs`). GPUI's other backends derive theirs differently (Windows from the UTF-16 `szDevice`
/// array, X11 all zero), so a monitor's name matches a display's uuid only on Wayland.
pub fn wayland_output_uuid(name: &str) -> uuid::Uuid {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, name.as_bytes())
}

/// Pairs each monitor (platform logical rectangle `(x, y, width, height)`) with a UI display, each display once. First a
/// monitor and a display that are the same output, whatever their rectangles: `monitor_names` are the monitors' output
/// names, `display_uuids` the displays' uuids. The others go by their rectangles ([`match_rest`]). GPUI's Wayland displays take
/// their origin from `wl_output.geometry`, which wlroots compositors (sway, river, labwc, Wayfire) send as 0,0 for
/// every output, so two outputs of the same size look the same and the rectangles paired them in GPUI's (hash) order:
/// on sway with two outputs, each overlay could open on the other output and show its pixels. The capture's monitors
/// are Xwayland's RandR outputs, which carry the Wayland output names (`X11-1`, `DP-1`), and GPUI names a Wayland
/// display by [`wayland_output_uuid`] of that name.
pub fn match_displays_named(
    monitors: &[(f32, f32, f32, f32)],
    monitor_names: &[&str],
    displays: &[(f32, f32, f32, f32)],
    display_uuids: &[Option<uuid::Uuid>],
) -> Vec<Option<usize>> {
    let mut result: Vec<Option<usize>> = vec![None; monitors.len()];
    let mut used = vec![false; displays.len()];
    for (i, name) in monitor_names.iter().enumerate().take(monitors.len()) {
        if name.is_empty() {
            continue;
        }
        let uuid = wayland_output_uuid(name);
        let found = (0..displays.len()).find(|&j| !used[j] && display_uuids.get(j).copied().flatten() == Some(uuid));
        if let Some(j) = found {
            result[i] = Some(j);
            used[j] = true;
        }
    }
    match_rest(monitors, displays, result, used)
}

/// Pairs `monitors` (the capture's) with GPUI's `displays` ([`match_displays_named`]).
pub fn match_monitors(monitors: &[sharex_capture::MonitorInfo], displays: &[std::rc::Rc<dyn gpui::PlatformDisplay>]) -> Vec<Option<usize>> {
    let monitor_rects: Vec<(f32, f32, f32, f32)> = monitors.iter().map(|m| m.logical).collect();
    let monitor_names: Vec<&str> = monitors.iter().map(|m| m.name.as_str()).collect();
    let display_rects: Vec<(f32, f32, f32, f32)> = displays
        .iter()
        .map(|d| {
            let b = d.bounds();
            (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
        })
        .collect();
    let display_uuids: Vec<Option<uuid::Uuid>> = displays.iter().map(|d| d.uuid().ok()).collect();
    match_displays_named(&monitor_rects, &monitor_names, &display_rects, &display_uuids)
}

/// Pairs the monitors without a `result` with the displays not `used` yet, by their rectangles. On Wayland the displays'
/// bounds come from `wl_output` (integer scale, mode size), so with a fractional scale they are not the monitor's logical
/// size (3840x2160 at 1.25 is 3072x1728 here but 1920x1080 there). In order: exact match of origin and size; match of
/// origin alone; if the counts are equal, the remaining monitors and displays pair in order; otherwise the display whose
/// size is closest (in ratio) to the monitor's.
fn match_rest(monitors: &[(f32, f32, f32, f32)], displays: &[(f32, f32, f32, f32)], mut result: Vec<Option<usize>>, mut used: Vec<bool>) -> Vec<Option<usize>> {
    const TOLERANCE: f32 = 2.0;
    let same_origin = |m: &(f32, f32, f32, f32), d: &(f32, f32, f32, f32)| (m.0 - d.0).abs() < TOLERANCE && (m.1 - d.1).abs() < TOLERANCE;
    let same_size = |m: &(f32, f32, f32, f32), d: &(f32, f32, f32, f32)| (m.2 - d.2).abs() < TOLERANCE && (m.3 - d.3).abs() < TOLERANCE;
    for pass in 0..2 {
        for (i, m) in monitors.iter().enumerate() {
            if result[i].is_some() {
                continue;
            }
            let found = displays.iter().enumerate().position(|(j, d)| !used[j] && same_origin(m, d) && (pass == 1 || same_size(m, d)));
            if let Some(j) = found {
                result[i] = Some(j);
                used[j] = true;
            }
        }
    }
    if monitors.len() == displays.len() {
        let mut free = (0..displays.len()).filter(|j| !used[*j]).collect::<Vec<_>>().into_iter();
        for slot in result.iter_mut().filter(|r| r.is_none()) {
            if let Some(j) = free.next() {
                *slot = Some(j);
                used[j] = true;
            }
        }
        return result;
    }
    for (i, m) in monitors.iter().enumerate() {
        if result[i].is_some() {
            continue;
        }
        let distance = |d: &(f32, f32, f32, f32)| (d.2.max(1.0) / m.2.max(1.0)).ln().abs() + (d.3.max(1.0) / m.3.max(1.0)).ln().abs();
        let best = displays.iter().enumerate().filter(|(j, _)| !used[*j]).min_by(|a, b| distance(a.1).total_cmp(&distance(b.1))).map(|(j, _)| j);
        if let Some(j) = best {
            result[i] = Some(j);
            used[j] = true;
        }
    }
    result
}

/// Whether GPUI's displays are X screens rather than monitors: its X11 backend (GPUI's Linux backend without
/// `WAYLAND_DISPLAY`, see [`on_wayland`]) has one display per X screen, at 0,0 with the whole screen's size
/// (gpui-pre-linux `linux/x11/display.rs`).
pub fn displays_are_x_screens(os: &str, wayland: bool) -> bool {
    matches!(os, "linux" | "freebsd") && !wayland
}

/// `monitors` in GPUI's units where GPUI's X11 backend and xcap disagree on the scale (#1442). GPUI takes its scale
/// from `GPUI_X11_SCALE_FACTOR`, else `Xft.dpi`, else the monitors' sizes in millimetres; xcap only from `Xft.dpi`,
/// else 1. So under a bare window manager (no `Xft.dpi`) at 2x, xcap's `logical` is in device pixels and GPUI's
/// windows are in half that. Each monitor whose `scale_factor` isn't `scale` (GPUI's: desktop pixels a GPUI pixel)
/// takes `bounds / scale` as its logical rectangle and `scale` as its scale factor. A monitor already at `scale`
/// (`Xft.dpi` set and no override) is left exactly as it was.
pub fn rescale_monitors(monitors: &mut [sharex_capture::MonitorInfo], scale: f32) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    for m in monitors.iter_mut().filter(|m| (m.scale_factor - scale).abs() > 0.001) {
        let b = m.bounds;
        m.logical = (b.x as f32 / scale, b.y as f32 / scale, b.width as f32 / scale, b.height as f32 / scale);
        m.scale_factor = scale;
    }
}

/// [`rescale_monitors`] with GPUI's own scale on its X11 backend ([`displays_are_x_screens`]): the X screen's width
/// over that of GPUI's display. Nothing changes on Windows, macOS and Wayland, where the capture's logical rectangles
/// are already in GPUI's units. Call it before [`match_monitors`] and [`overlay_bounds`].
pub fn monitors_in_gpui_units(monitors: &mut [sharex_capture::MonitorInfo], cx: &gpui::App) {
    if let Some(scale) = measure_gpui_x11_scale(cx) {
        rescale_monitors(monitors, scale);
    }
}

/// GPUI's X11 scale as [`measure_gpui_x11_scale`] last found it, as `f32` bits; 0 before it ran or off GPUI's X11
/// backend. GPUI fixes its X11 scale as it starts, and both widths it is measured from are the ones the X server gave
/// as each connection opened, so it never changes while the app runs.
static GPUI_X11_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// GPUI's scale on its X11 backend ([`displays_are_x_screens`]), the X screen's width over that of GPUI's display,
/// remembered for [`gpui_monitors`]. `None` on Windows, macOS and Wayland.
fn measure_gpui_x11_scale(cx: &gpui::App) -> Option<f32> {
    let wayland = on_wayland();
    if !displays_are_x_screens(std::env::consts::OS, wayland) {
        return None;
    }
    // GPUI's primary display is the default X screen, the one the app's own X connection measures.
    let scale = cx.primary_display().and_then(|d| sharex_ui::native::x11_desktop_scale(d.bounds()))?;
    if scale.is_finite() && scale > 0.0 {
        GPUI_X11_SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    Some(scale)
}

/// Measures GPUI's X11 scale as the app starts, for [`gpui_monitors`] (#1490), and returns it for the log. `None` on
/// Windows, macOS and Wayland.
pub fn remember_gpui_scale(cx: &gpui::App) -> Option<f32> {
    measure_gpui_x11_scale(cx)
}

/// The capture's monitors ([`sharex_capture::monitors`]) in GPUI's units, for the windows that place themselves from
/// a monitor's `logical` rectangle and `scale_factor` (the Actions toolbar, toasts, the tray menu, Pin to screen, the
/// recording bar and the recording border's window where there's no layer shell), where no `App` is at hand:
/// [`rescale_monitors`] with the scale [`remember_gpui_scale`] measured. The same list as the capture's on Windows,
/// macOS and Wayland, and on X11 where GPUI and xcap agree on the scale.
pub fn gpui_monitors() -> anyhow::Result<Vec<sharex_capture::MonitorInfo>> {
    let mut monitors = sharex_capture::monitors()?;
    rescale_to_remembered(&mut monitors);
    Ok(monitors)
}

/// [`rescale_monitors`] with the scale [`remember_gpui_scale`] measured; nothing before it ran.
fn rescale_to_remembered(monitors: &mut [sharex_capture::MonitorInfo]) {
    let bits = GPUI_X11_SCALE.load(std::sync::atomic::Ordering::Relaxed);
    if bits != 0 {
        rescale_monitors(monitors, f32::from_bits(bits));
    }
}

/// The bounds of a normal (not layer-shell) overlay window over `monitor` (platform logical rectangle
/// `(x, y, width, height)`), given the bounds of the display [`match_monitors`] paired with it, if any.
/// With `x_screens` ([`displays_are_x_screens`]) and several monitors, the one at 0,0 is paired with the X screen,
/// which spans them all: a display that contains the monitor and is larger than it is such a screen, and the window
/// takes the monitor's own rectangle. Otherwise the display's bounds (one display per monitor: Windows, macOS,
/// Wayland) and, with no display, the monitor's.
pub fn overlay_bounds(monitor: (f32, f32, f32, f32), display: Option<Bounds<Pixels>>, x_screens: bool) -> Bounds<Pixels> {
    const TOLERANCE: f32 = 2.0;
    let (x, y, w, h) = monitor;
    let own = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let Some(d) = display else {
        return own;
    };
    if !x_screens {
        return d;
    }
    let (dx, dy) = (f32::from(d.origin.x), f32::from(d.origin.y));
    let (dw, dh) = (f32::from(d.size.width), f32::from(d.size.height));
    let contains = dx <= x + TOLERANCE && dy <= y + TOLERANCE && dx + dw + TOLERANCE >= x + w && dy + dh + TOLERANCE >= y + h;
    let larger = dw > w + TOLERANCE || dh > h + TOLERANCE;
    if contains && larger { own } else { d }
}

/// How a region overlay window is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayStyle {
    /// Windows: a frameless fullscreen popup covering the monitor exactly.
    Fullscreen,
    /// macOS and X11: a borderless window over the display (a macOS fullscreen window would open a new Space).
    Windowed,
    /// Wayland: a wlr-layer-shell surface on the overlay layer, so the compositor neither tiles nor frames it.
    LayerShell,
}

/// Which style to try for `os` (`std::env::consts::OS`) in a Wayland (`true`) or other session. Whether the
/// compositor offers layer-shell is only known when the window is opened, so the caller falls back to `Windowed`.
pub fn overlay_style(os: &str, wayland: bool) -> OverlayStyle {
    match os {
        "windows" => OverlayStyle::Fullscreen,
        "linux" if wayland => OverlayStyle::LayerShell,
        _ => OverlayStyle::Windowed,
    }
}

/// Whether GPUI will open its windows on Wayland: its Linux backend picks Wayland when `WAYLAND_DISPLAY` is set and
/// not empty, else X11 (`DISPLAY`), and ignores `XDG_SESSION_TYPE`. A layer-shell kind on the X11 backend is not
/// refused but opens a framed window, so this has to agree with GPUI exactly.
pub fn on_wayland() -> bool {
    session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref())
}

/// [`on_wayland`] for this value of `WAYLAND_DISPLAY`.
fn session_is_wayland(wayland_display: Option<&str>) -> bool {
    wayland_display.is_some_and(|d| !d.is_empty())
}

/// Whether `error` (from opening a window) means the compositor has no layer-shell.
#[cfg(target_os = "linux")]
pub fn layer_shell_unsupported(error: &anyhow::Error) -> bool {
    error.is::<gpui::layer_shell::LayerShellNotSupportedError>()
}

#[cfg(not(target_os = "linux"))]
pub fn layer_shell_unsupported(_error: &anyhow::Error) -> bool {
    false
}

/// Layer-shell options for one monitor's overlay: all four edges anchored, overlay layer, over panels, and the
/// keyboard `Exclusive` on every overlay, one or several (see [`overlay_takes_keys`]).
///
/// Several overlays used to be `OnDemand`, so that a user could type on any monitor, but compositors don't hand an
/// `OnDemand` surface the keyboard on their own: sway gives it one at map and takes it back for the window below when
/// it next arranges that output, so Escape closed the main window (#1475). Mixing one `Exclusive` overlay with
/// `OnDemand` ones failed the same way, as the last surface to map was an `OnDemand` one. With every overlay
/// `Exclusive`, the compositor keeps the keyboard on one of them (sway and KWin: the last to map).
#[cfg(target_os = "linux")]
pub fn layer_shell_options() -> gpui::layer_shell::LayerShellOptions {
    use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    LayerShellOptions {
        namespace: "sharex-region".into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        exclusive_zone: Some(px(-1.0)),
        exclusive_edge: None,
        margin: None,
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
    }
}

#[cfg(target_os = "linux")]
pub fn overlay_window_kind(style: OverlayStyle) -> WindowKind {
    if style == OverlayStyle::LayerShell { WindowKind::LayerShell(layer_shell_options()) } else { WindowKind::PopUp }
}

/// `WindowKind::LayerShell` only exists in GPUI on Linux, so everywhere else the overlay is a popup.
#[cfg(not(target_os = "linux"))]
pub fn overlay_window_kind(_style: OverlayStyle) -> WindowKind {
    WindowKind::PopUp
}

/// Whether an overlay window focuses the tool's keys when it opens. `focus`: it is the overlay the tool activates
/// (the pointer's monitor, or the first when the pointer is unknown). Layer-shell overlays all do: the compositor
/// picks which one holds the keyboard (`layer_shell_options`), and it need not be the activated one (sway gives it to
/// the last to map), so every overlay has the tool's focus handle focused and the keys reach the tool, whose overlays
/// share one state, whichever surface has them. Elsewhere only the activated window, as the window system gives the
/// keyboard to that one.
pub fn overlay_takes_keys(style: OverlayStyle, focus: bool) -> bool {
    focus || style == OverlayStyle::LayerShell
}

/// The order in which a tool opens its `count` overlays, as monitor indices. Layer-shell: the activated one
/// (`focus`, the pointer's monitor) last, as sway and KWin keep the keyboard on the last overlay to map and don't
/// move it to another `Exclusive` one on a click (sway), so it lands where the user starts, e.g. typing into Region
/// capture's text box there. Elsewhere monitor order, as before.
pub fn overlay_open_order(style: OverlayStyle, count: usize, focus: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    if style == OverlayStyle::LayerShell && focus < count {
        order.retain(|&i| i != focus);
        order.push(focus);
    }
    order
}

/// Options for one monitor's overlay window. `focus`: the window is activated ([`overlay_takes_keys`]).
pub fn overlay_window_options(style: OverlayStyle, bounds: Bounds<Pixels>, display_id: Option<gpui::DisplayId>, focus: bool) -> WindowOptions {
    // A layer surface gets a real size: GPUI also sizes its wp_viewport from it, and a 0x0 viewport is a protocol
    // error that drops the Wayland connection. The caller passes the output's logical size for layer surfaces.
    WindowOptions {
        window_bounds: Some(if style == OverlayStyle::Fullscreen { WindowBounds::Fullscreen(bounds) } else { WindowBounds::Windowed(bounds) }),
        titlebar: None::<TitlebarOptions>,
        focus,
        show: true,
        kind: overlay_window_kind(style),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    }
}

/// Image pixels per logical pixel of an overlay window that shows `image_width` pixels of the capture across its
/// width. Matches the window's scale factor for physical-pixel captures and also handles backends that return a
/// different capture resolution. Falls back to the scale factor before the window has a size.
pub fn image_scale(window: &Window, image_width: u32) -> f32 {
    let width = f32::from(window.viewport_size().width);
    if width > 0.0 && image_width > 0 { image_width as f32 / width } else { window.scale_factor() }
}

#[cfg(test)]
mod overlay_style_tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn style_per_platform_and_session() {
        assert_eq!(overlay_style("windows", false), OverlayStyle::Fullscreen);
        assert_eq!(overlay_style("windows", true), OverlayStyle::Fullscreen);
        assert_eq!(overlay_style("macos", false), OverlayStyle::Windowed);
        assert_eq!(overlay_style("macos", true), OverlayStyle::Windowed);
        assert_eq!(overlay_style("linux", false), OverlayStyle::Windowed);
        assert_eq!(overlay_style("linux", true), OverlayStyle::LayerShell);
        assert_eq!(overlay_style("freebsd", true), OverlayStyle::Windowed);
    }

    #[test]
    fn wayland_detection_follows_gpui() {
        // GPUI: WAYLAND_DISPLAY non-empty means Wayland, whatever XDG_SESSION_TYPE says.
        assert!(session_is_wayland(Some("wayland-1")));
        assert!(session_is_wayland(Some("/run/user/1000/wayland-0")));
        assert!(!session_is_wayland(Some("")));
        assert!(!session_is_wayland(None));
    }

    /// By their rectangles alone.
    fn match_displays(monitors: &[(f32, f32, f32, f32)], displays: &[(f32, f32, f32, f32)]) -> Vec<Option<usize>> {
        match_displays_named(monitors, &[], displays, &[])
    }

    #[test]
    fn displays_match_exactly() {

        let m = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1280.0, 1024.0)];
        let d = [(1920.0, 0.0, 1280.0, 1024.0), (0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_displays(&m, &d), vec![Some(1), Some(0)]);
    }

    #[test]
    fn displays_match_by_origin_with_fractional_scale() {
        // 3840x2160 at 1.25 is 3072x1728 logical, but wl_output reports 1920x1080 (integer scale 2).
        let m = [(0.0, 0.0, 3072.0, 1728.0), (3072.0, 0.0, 1920.0, 1080.0)];
        let d = [(0.0, 0.0, 1920.0, 1080.0), (3072.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_displays(&m, &d), vec![Some(0), Some(1)]);
    }

    #[test]
    fn displays_match_by_index_when_counts_are_equal() {
        let m = [(0.0, 0.0, 3072.0, 1728.0), (3072.0, 0.0, 2000.0, 1000.0)];
        let d = [(10.0, 10.0, 1920.0, 1080.0), (5000.0, 0.0, 1000.0, 500.0)];
        assert_eq!(match_displays(&m, &d), vec![Some(0), Some(1)]);
    }

    #[test]
    fn displays_match_by_size_ratio_when_counts_differ() {
        let m = [(0.0, 0.0, 3000.0, 1000.0), (3000.0, 0.0, 1000.0, 1000.0)];
        let d = [(50.0, 50.0, 3000.0, 1000.0), (60.0, 60.0, 1000.0, 1000.0), (70.0, 70.0, 500.0, 500.0)];
        assert_eq!(match_displays(&m, &d), vec![Some(0), Some(1)]);
        // Fewer displays than monitors: the extra monitor has none, and no display is used twice.
        assert_eq!(match_displays(&m, &d[..1]), vec![Some(0), None]);
        assert_eq!(match_displays(&m, &[]), vec![None, None]);
    }

    #[test]
    fn displays_match_by_output_name_first() {
        // sway with two 1280x800 outputs side by side: wl_output.geometry puts both at 0,0, and GPUI lists them in hash
        // order, here X11-2 first. By rectangle X11-1 (at 0,0) took X11-2's display.
        let m = [(0.0, 0.0, 1280.0, 800.0), (1280.0, 0.0, 1280.0, 800.0)];
        let names = ["X11-1", "X11-2"];
        let d = [(0.0, 0.0, 1280.0, 800.0), (0.0, 0.0, 1280.0, 800.0)];
        assert_eq!(match_displays(&m, &d), vec![Some(0), Some(1)]);
        let uuids = [Some(wayland_output_uuid("X11-2")), Some(wayland_output_uuid("X11-1"))];
        assert_eq!(match_displays_named(&m, &names, &d, &uuids), vec![Some(1), Some(0)]);
        // A monitor without a name, or a display without a uuid, falls back to the rectangles among those left.
        assert_eq!(match_displays_named(&m, &["", "X11-2"], &d, &uuids), vec![Some(1), Some(0)]);
        assert_eq!(match_displays_named(&m, &names, &d, &[None, Some(wayland_output_uuid("X11-1"))]), vec![Some(1), Some(0)]);
        // No names (Windows' uuids hash the UTF-16 device name, X11's are zero): the rectangle rules as before.
        let fractional = [(0.0, 0.0, 3072.0, 1728.0), (3072.0, 0.0, 1920.0, 1080.0)];
        let fd = [(3072.0, 0.0, 1920.0, 1080.0), (0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_displays_named(&fractional, &["", ""], &fd, &[None, Some(uuid::Uuid::nil())]), vec![Some(1), Some(0)]);
        // Each display is used once, even if two monitors had the same name.
        assert_eq!(match_displays_named(&m, &["X11-1", "X11-1"], &d, &uuids), vec![Some(1), Some(0)]);
    }

    #[test]
    fn wayland_output_uuid_is_gpuis() {
        // Uuid::new_v5(NAMESPACE_DNS, "DP-1"), as gpui-pre-linux names the output (Python's uuid5 gives the same).
        assert_eq!(wayland_output_uuid("DP-1").to_string(), "09e7b298-aad0-546d-a4de-adcb9106fd7d");
        assert_ne!(wayland_output_uuid("DP-1"), wayland_output_uuid("DP-2"));
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Each monitor's overlay over `displays` (`match_displays` then `overlay_bounds`), as rectangles.
    fn overlays(monitors: &[(f32, f32, f32, f32)], displays: &[(f32, f32, f32, f32)], x_screens: bool) -> Vec<Bounds<Pixels>> {
        let matched = match_displays(monitors, displays);
        monitors.iter().zip(matched).map(|(m, d)| overlay_bounds(*m, d.map(|i| rect(displays[i].0, displays[i].1, displays[i].2, displays[i].3)), x_screens)).collect()
    }

    #[test]
    fn x_screens_only_on_gpuis_x11_backend() {
        assert!(displays_are_x_screens("linux", false));
        assert!(displays_are_x_screens("freebsd", false));
        assert!(!displays_are_x_screens("linux", true));
        assert!(!displays_are_x_screens("windows", false));
        assert!(!displays_are_x_screens("macos", false));
    }

    #[test]
    fn x11_screen_display_gives_each_monitor_its_own_rect() {
        // #1432, Xorg dummy: DUMMY0 1280x720 at 0,0 and DUMMY1 1920x1080 at 1280,0; GPUI reports one display, the
        // X screen, 3200x1080 at 0,0. DUMMY0's overlay covered the whole screen.
        let m = [(1280.0, 0.0, 1920.0, 1080.0), (0.0, 0.0, 1280.0, 720.0)];
        let screen = [(0.0, 0.0, 3200.0, 1080.0)];
        assert_eq!(overlays(&m, &screen, true), vec![rect(1280.0, 0.0, 1920.0, 1080.0), rect(0.0, 0.0, 1280.0, 720.0)]);
        // The other order: the large monitor at 0,0, the small one on its right.
        let m = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1280.0, 720.0)];
        assert_eq!(overlays(&m, &screen, true), vec![rect(0.0, 0.0, 1920.0, 1080.0), rect(1920.0, 0.0, 1280.0, 720.0)]);
        // Stacked, and with no monitor at 0,0 (the screen's corner is empty).
        let m = [(0.0, 0.0, 1280.0, 720.0), (0.0, 720.0, 1280.0, 720.0)];
        assert_eq!(overlays(&m, &[(0.0, 0.0, 1280.0, 1440.0)], true), vec![rect(0.0, 0.0, 1280.0, 720.0), rect(0.0, 720.0, 1280.0, 720.0)]);
        let m = [(0.0, 360.0, 1280.0, 720.0), (1280.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(overlays(&m, &screen, true), vec![rect(0.0, 360.0, 1280.0, 720.0), rect(1280.0, 0.0, 1920.0, 1080.0)]);
        // One monitor filling the screen: unchanged.
        assert_eq!(overlays(&[(0.0, 0.0, 1920.0, 1080.0)], &[(0.0, 0.0, 1920.0, 1080.0)], true), vec![rect(0.0, 0.0, 1920.0, 1080.0)]);
        // HiDPI X11 at 2x: GPUI divides the screen by the scale, as the platform's logical rects are.
        let m = [(0.0, 0.0, 640.0, 360.0), (640.0, 0.0, 960.0, 540.0)];
        assert_eq!(overlays(&m, &[(0.0, 0.0, 1600.0, 540.0)], true), vec![rect(0.0, 0.0, 640.0, 360.0), rect(640.0, 0.0, 960.0, 540.0)]);
    }

    fn monitor(bounds: (i32, i32, u32, u32), scale: f32, logical: (f32, f32, f32, f32)) -> sharex_capture::MonitorInfo {
        let bounds = sharex_capture::PixelRect { x: bounds.0, y: bounds.1, width: bounds.2, height: bounds.3 };
        sharex_capture::MonitorInfo { name: String::new(), primary: false, bounds, scale_factor: scale, logical, id: 0 }
    }

    #[test]
    fn x11_monitors_take_gpuis_scale_where_xcap_has_another() {
        // #1442: no Xft.dpi, GPUI at 2x from RandR's millimetres, xcap at 1x. Two 1920x1080 monitors side by side: the
        // X screen is 3840x1080, GPUI's display 1920x540, and xcap's logical rects are the device pixels.
        let mut m = [monitor((0, 0, 1920, 1080), 1.0, (0.0, 0.0, 1920.0, 1080.0)), monitor((1920, 0, 1920, 1080), 1.0, (1920.0, 0.0, 1920.0, 1080.0))];
        let logical: Vec<_> = m.iter().map(|m| m.logical).collect();
        // Before: the monitor at 0,0 pairs with the display by origin and takes it whole; the other is twice too big.
        assert_eq!(overlays(&logical, &[(0.0, 0.0, 1920.0, 540.0)], true), vec![rect(0.0, 0.0, 1920.0, 540.0), rect(1920.0, 0.0, 1920.0, 1080.0)]);
        rescale_monitors(&mut m, 2.0);
        assert_eq!((m[0].logical, m[1].logical), ((0.0, 0.0, 960.0, 540.0), (960.0, 0.0, 960.0, 540.0)));
        assert_eq!((m[0].scale_factor, m[1].scale_factor), (2.0, 2.0));
        let logical: Vec<_> = m.iter().map(|m| m.logical).collect();
        assert_eq!(overlays(&logical, &[(0.0, 0.0, 1920.0, 540.0)], true), vec![rect(0.0, 0.0, 960.0, 540.0), rect(960.0, 0.0, 960.0, 540.0)]);
        // GPUI_X11_SCALE_FACTOR=1.5 under Xft.dpi 192 (xcap at 2x): GPUI's scale wins.
        let mut m = [monitor((0, 0, 2560, 1440), 2.0, (0.0, 0.0, 1280.0, 720.0))];
        rescale_monitors(&mut m, 1.5);
        assert_eq!(m[0].logical, (0.0, 0.0, 2560.0 / 1.5, 960.0));
    }

    #[test]
    fn windows_take_the_scale_measured_as_the_app_started() {
        // #1490: the only test that touches the remembered scale. Before it is measured (Windows, macOS, Wayland, or
        // before the app started) the capture's monitors are kept as they are.
        let xcap = || [monitor((0, 0, 1920, 1080), 1.0, (0.0, 0.0, 1920.0, 1080.0)), monitor((1920, 0, 1920, 1080), 1.0, (1920.0, 0.0, 1920.0, 1080.0))];
        let mut m = xcap();
        rescale_to_remembered(&mut m);
        assert_eq!((m[1].logical, m[1].scale_factor), ((1920.0, 0.0, 1920.0, 1080.0), 1.0));
        // GPUI at 2x from RandR, xcap at 1x: the toolbar, toasts, the tray menu, pins and the recording border get
        // GPUI's units.
        GPUI_X11_SCALE.store(2.0f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        let mut m = xcap();
        rescale_to_remembered(&mut m);
        assert_eq!((m[0].logical, m[1].logical, m[1].scale_factor), ((0.0, 0.0, 960.0, 540.0), (960.0, 0.0, 960.0, 540.0), 2.0));
        GPUI_X11_SCALE.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn monitors_at_gpuis_scale_stay_exactly_as_they_are() {
        // Xft.dpi 144: xcap truncates 2560 / 1.5 to 1706, and that is kept to the pixel, as is a scale a float's
        // rounding away (GPUI's scale is the screen width over the display's width).
        let mut m = [monitor((0, 0, 2560, 1440), 1.5, (0.0, 0.0, 1706.0, 960.0)), monitor((2560, 0, 2560, 1440), 1.5, (1706.0, 0.0, 1706.0, 960.0))];
        rescale_monitors(&mut m, 5120.0 / (5120.0 / 1.5));
        assert_eq!((m[0].logical, m[1].logical), ((0.0, 0.0, 1706.0, 960.0), (1706.0, 0.0, 1706.0, 960.0)));
        // Not a usable scale: nothing changes.
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mut m = [monitor((0, 0, 1920, 1080), 1.0, (0.0, 0.0, 1920.0, 1080.0))];
            rescale_monitors(&mut m, bad);
            assert_eq!((m[0].logical, m[0].scale_factor), ((0.0, 0.0, 1920.0, 1080.0), 1.0));
        }
    }

    #[test]
    fn per_monitor_displays_keep_their_bounds() {
        // Windows and macOS: one display per monitor, within the tolerance of the platform rect.
        let m = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1280.0, 1024.0)];
        let d = [(1920.0, 0.0, 1280.0, 1024.0), (0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(overlays(&m, &d, false), vec![rect(0.0, 0.0, 1920.0, 1080.0), rect(1920.0, 0.0, 1280.0, 1024.0)]);
        assert_eq!(overlay_bounds((0.0, 0.0, 1920.0, 1080.0), Some(rect(0.0, 0.0, 1921.0, 1080.0)), true), rect(0.0, 0.0, 1921.0, 1080.0));
        // Wayland with a fractional scale: the wl_output bounds are smaller than the logical rect; kept as before.
        let m = [(0.0, 0.0, 3072.0, 1728.0), (3072.0, 0.0, 1920.0, 1080.0)];
        let d = [(0.0, 0.0, 1920.0, 1080.0), (3072.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(overlays(&m, &d, false), vec![rect(0.0, 0.0, 1920.0, 1080.0), rect(3072.0, 0.0, 1920.0, 1080.0)]);
        // A display beside the monitor, larger but not containing it, is not a screen around it.
        assert_eq!(overlay_bounds((0.0, 0.0, 1280.0, 720.0), Some(rect(10.0, 10.0, 1920.0, 1080.0)), true), rect(10.0, 10.0, 1920.0, 1080.0));
        // GNOME Wayland without layer-shell: xcap divides the Xwayland monitors by the largest output scale, so a 1x
        // monitor beside a 2x one is 960x540 while GPUI's display is 1920x1080. Not X screens: the display's bounds.
        assert_eq!(overlays(&[(0.0, 0.0, 960.0, 540.0), (960.0, 0.0, 1920.0, 1080.0)], &[(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1920.0, 1080.0)], false), vec![rect(0.0, 0.0, 1920.0, 1080.0), rect(1920.0, 0.0, 1920.0, 1080.0)]);
        // No display: the monitor's own rect.
        assert_eq!(overlay_bounds((5.0, 6.0, 7.0, 8.0), None, true), rect(5.0, 6.0, 7.0, 8.0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn layer_shell_options_cover_output() {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
        let options = layer_shell_options();
        assert_eq!(options.anchor, Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(options.layer, Layer::Overlay);
        assert_eq!(options.namespace, "sharex-region");
        assert_eq!(options.exclusive_zone, Some(px(-1.0)));
        assert_eq!(options.margin, None);
        // Every overlay, one or several: an `OnDemand` one lost the keyboard to the window below on sway (#1475).
        assert_eq!(options.keyboard_interactivity, KeyboardInteractivity::Exclusive);
        let b = Bounds::new(point(px(0.0), px(0.0)), size(px(10.0), px(10.0)));
        for focus in [true, false] {
            match overlay_window_options(OverlayStyle::LayerShell, b, None, focus).kind {
                WindowKind::LayerShell(o) => assert_eq!(o.keyboard_interactivity, KeyboardInteractivity::Exclusive),
                _ => panic!("expected a layer-shell kind"),
            }
        }
    }

    #[test]
    fn layer_shell_overlays_all_take_the_keys() {
        // Wayland: the compositor picks the overlay that holds the keyboard, so each one focuses the tool's keys.
        assert!(overlay_takes_keys(OverlayStyle::LayerShell, true));
        assert!(overlay_takes_keys(OverlayStyle::LayerShell, false));
        // Elsewhere only the activated window, which the window system gives the keyboard (X11 grabs it for that one).
        for style in [OverlayStyle::Fullscreen, OverlayStyle::Windowed] {
            assert!(overlay_takes_keys(style, true));
            assert!(!overlay_takes_keys(style, false));
        }
    }

    #[test]
    fn layer_shell_overlays_open_the_pointers_last() {
        // The compositor keeps the keyboard on the last layer surface to map, so the pointer's overlay opens last.
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 3, 0), vec![1, 2, 0]);
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 3, 1), vec![0, 2, 1]);
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 3, 2), vec![0, 1, 2]);
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 1, 0), vec![0]);
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 0, 0), Vec::<usize>::new());
        // An index past the end (no such monitor) keeps monitor order.
        assert_eq!(overlay_open_order(OverlayStyle::LayerShell, 2, 5), vec![0, 1]);
        // X11, macOS, Windows: monitor order, as before.
        for style in [OverlayStyle::Fullscreen, OverlayStyle::Windowed] {
            assert_eq!(overlay_open_order(style, 3, 0), vec![0, 1, 2]);
            assert_eq!(overlay_open_order(style, 3, 2), vec![0, 1, 2]);
        }
    }

    #[test]
    fn layer_shell_requests_a_real_size() {
        // A 0x0 request becomes a 0x0 wp_viewport, which is a Wayland protocol error.
        let b = Bounds::new(point(px(5.0), px(6.0)), size(px(3072.0), px(1728.0)));
        match overlay_window_options(OverlayStyle::LayerShell, b, None, true).window_bounds {
            Some(WindowBounds::Windowed(w)) => assert_eq!((f32::from(w.size.width), f32::from(w.size.height)), (3072.0, 1728.0)),
            _ => panic!("expected windowed bounds"),
        }
        match overlay_window_options(OverlayStyle::Windowed, b, None, true).window_bounds {
            Some(WindowBounds::Windowed(w)) => assert_eq!(f32::from(w.size.width), 3072.0),
            _ => panic!("expected windowed bounds"),
        }
    }

    #[test]
    fn window_options_use_matching_kind() {
        let b = Bounds::new(point(px(0.0), px(0.0)), size(px(10.0), px(10.0)));
        #[cfg(target_os = "linux")]
        assert!(matches!(overlay_window_options(OverlayStyle::LayerShell, b, None, true).kind, WindowKind::LayerShell(_)));
        #[cfg(not(target_os = "linux"))]
        assert!(matches!(overlay_window_options(OverlayStyle::LayerShell, b, None, true).kind, WindowKind::PopUp));
        assert!(matches!(overlay_window_options(OverlayStyle::Windowed, b, None, true).kind, WindowKind::PopUp));
        assert!(matches!(overlay_window_options(OverlayStyle::Fullscreen, b, None, true).window_bounds, Some(WindowBounds::Fullscreen(_))));
    }
}

