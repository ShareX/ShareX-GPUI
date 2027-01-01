//! `zxdg_output_manager_v1` version 3, which libwayshot (inside xcap) binds. xcap calls libwayshot on Wayland
//! sessions to read the output scale (`Monitor::{scale_factor, x, y, width, height}`) and as the last rung of its
//! Wayland capture, and libwayshot `panic!`s when the compositor lacks the global or offers an older version (WSLg's
//! Weston offers xdg-output below version 3). A panic there takes the whole app down at startup, so every xcap monitor
//! call is checked here first: when xdg-output 3 is unavailable, `monitors()` falls back to `wl_output` and capture
//! returns an error instead of calling xcap.

use crate::{MonitorInfo, PixelRect};
use anyhow::{Context, Result};
use std::sync::OnceLock;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::{self, Transform, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

/// The version libwayshot binds (`3..=3`).
const REQUIRED_VERSION: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum XdgOutputStatus {
    Supported,
    Unsupported(Option<u32>),
}

/// Why xcap's monitor and Wayland capture calls cannot be used in this session, or `None` when they are safe.
pub(crate) fn xcap_unsupported() -> Option<String> {
    match status() {
        XdgOutputStatus::Supported => None,
        XdgOutputStatus::Unsupported(version) => Some(unsupported_reason(version)),
    }
}

/// Monitor list read straight from `wl_output` when xcap would panic (`None` when xcap is safe to call).
pub(crate) fn fallback_monitors() -> Option<Result<Vec<MonitorInfo>>> {
    match status() {
        XdgOutputStatus::Supported => None,
        XdgOutputStatus::Unsupported(version) => Some(wl_output_monitors(version)),
    }
}

/// The monitors from `wl_output` for a session where xcap can't list them at all because there is no X server to ask
/// (#1423: xcap's Linux `Monitor::all` goes through XCB and RandR even on Wayland). The caller gives them the geometry
/// the xcap list gets (`correct_monitors`: xdg-output's logical rectangles where libwayshot can read them).
pub(crate) fn outputs_without_xcap() -> Result<Vec<MonitorInfo>> {
    let version = probe_xdg_output_version().ok().flatten();
    wl_output_monitors(version)
}

/// Whether an advertised `zxdg_output_manager_v1` version (`None`: not advertised) is one libwayshot accepts.
pub(super) fn version_supported(version: Option<u32>) -> bool {
    version.is_some_and(|v| v >= REQUIRED_VERSION)
}

fn status() -> XdgOutputStatus {
    static STATUS: OnceLock<XdgOutputStatus> = OnceLock::new();
    if let Some(&cached) = STATUS.get() {
        return cached;
    }
    if !session_uses_wayland() || !super::super::wayland_display() {
        return *STATUS.get_or_init(|| XdgOutputStatus::Supported);
    }
    let version = match probe_xdg_output_version() {
        Ok(version) => version,
        Err(e) => {
            log::debug!("could not read the Wayland registry, leaving xcap to fail on its own: {e:#}");
            return XdgOutputStatus::Supported;
        }
    };
    let detected = if version_supported(version) { XdgOutputStatus::Supported } else { XdgOutputStatus::Unsupported(version) };
    *STATUS.get_or_init(|| detected)
}

/// Whether xcap treats this session as Wayland.
pub(crate) fn session_uses_wayland() -> bool {
    let session_type = std::env::var_os("XDG_SESSION_TYPE");
    let wayland_display = std::env::var_os("WAYLAND_DISPLAY");
    xcap_uses_wayland(session_type.as_deref().map(|v| v.to_string_lossy()).as_deref(), wayland_display.as_deref().map(|v| v.to_string_lossy()).as_deref())
}

/// xcap's own `wayland_detect`: the session type says Wayland, or the display name contains "wayland".
fn xcap_uses_wayland(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    session_type == Some("wayland") || wayland_display.is_some_and(|d| d.to_lowercase().contains("wayland"))
}

fn unsupported_reason(version: Option<u32>) -> String {
    let offered = version.map_or_else(|| "does not offer it".to_string(), |v| format!("offers version {v}"));
    format!("this Wayland compositor needs zxdg_output_manager_v1 version {REQUIRED_VERSION} for xcap capture but {offered}")
}

/// The highest `zxdg_output_manager_v1` version in `globals`, if any.
pub(super) fn xdg_output_version_in(globals: &[(String, u32)]) -> Option<u32> {
    globals.iter().filter(|(interface, _)| interface == "zxdg_output_manager_v1").map(|(_, v)| *v).max()
}

fn probe_xdg_output_version() -> Result<Option<u32>> {
    let conn = Connection::connect_to_env().context("no Wayland display")?;
    Ok(xdg_output_version_in(&registry_globals(&conn)?))
}

/// The interfaces the compositor offers, with their versions.
pub(super) fn registry_globals(conn: &Connection) -> Result<Vec<(String, u32)>> {
    let (globals, _queue) = registry_queue_init::<Probe>(conn).context("reading the Wayland registry")?;
    Ok(globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect())
}

/// Reads active monitors from `wl_output` without touching `zxdg_output_manager_v1` or xcap.
fn wl_output_monitors(xdg_version: Option<u32>) -> Result<Vec<MonitorInfo>> {
    let conn = Connection::connect_to_env().with_context(|| unsupported_reason(xdg_version))?;
    let (globals, _registry_queue) = registry_queue_init::<Probe>(&conn).with_context(|| unsupported_reason(xdg_version))?;
    let output_globals: Vec<(u32, u32)> = globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|g| g.interface == "wl_output" && g.version >= 1)
        .map(|g| (g.name, g.version))
        .collect();
    if output_globals.is_empty() {
        anyhow::bail!(unsupported_reason(xdg_version));
    }

    let mut queue = conn.new_event_queue::<OutputCollector>();
    let qh = queue.handle();
    let max_supported = WlOutput::interface().version;
    let mut collector = OutputCollector { outputs: Vec::with_capacity(output_globals.len()) };
    let mut proxies = Vec::with_capacity(output_globals.len());
    for (index, (name, version)) in output_globals.into_iter().enumerate() {
        let proxy = globals.registry().bind::<WlOutput, _, _>(name, version.min(max_supported), &qh, index);
        proxies.push(proxy);
        collector.outputs.push(RawWlOutput::new(name));
    }
    queue.roundtrip(&mut collector).with_context(|| unsupported_reason(xdg_version))?;
    for proxy in proxies {
        if proxy.version() >= 3 {
            proxy.release();
        }
    }
    let _ = conn.flush();

    let monitors = monitors_from_wl_outputs(&collector.outputs);
    anyhow::ensure!(!monitors.is_empty(), "{}", unsupported_reason(xdg_version));
    Ok(monitors)
}

#[derive(Clone, Debug)]
struct RawWlOutput {
    global_name: u32,
    name: String,
    model: String,
    x: i32,
    y: i32,
    current_mode: Option<(i32, i32)>,
    preferred_mode: Option<(i32, i32)>,
    scale: i32,
    transform: Transform,
}

impl RawWlOutput {
    fn new(global_name: u32) -> Self {
        Self {
            global_name,
            name: String::new(),
            model: String::new(),
            x: 0,
            y: 0,
            current_mode: None,
            preferred_mode: None,
            scale: 1,
            transform: Transform::Normal,
        }
    }
}

fn monitors_from_wl_outputs(outputs: &[RawWlOutput]) -> Vec<MonitorInfo> {
    let mut monitors = Vec::with_capacity(outputs.len());
    for out in outputs {
        let Some((mode_w, mode_h)) = out.current_mode.or(out.preferred_mode) else { continue };
        if mode_w <= 0 || mode_h <= 0 {
            continue;
        }
        let (width, height) = if super::ext_copy::is_turned(out.transform) { (mode_h as u32, mode_w as u32) } else { (mode_w as u32, mode_h as u32) };
        let scale = out.scale.max(1) as f32;
        let name = if !out.name.is_empty() {
            out.name.clone()
        } else if !out.model.is_empty() {
            out.model.clone()
        } else {
            format!("wl_output-{}", out.global_name)
        };
        let bounds = PixelRect {
            x: (out.x as f32 * scale).round() as i32,
            y: (out.y as f32 * scale).round() as i32,
            width,
            height,
        };
        let logical = (out.x as f32, out.y as f32, width as f32 / scale, height as f32 / scale);
        monitors.push(MonitorInfo { id: 0, name, primary: false, bounds, scale_factor: scale, logical });
    }
    mark_primary(&mut monitors);
    monitors
}

/// Where no X server says which monitor is primary: the one at the desktop's origin, else the first.
pub(crate) fn mark_primary(monitors: &mut [MonitorInfo]) {
    if let Some(primary_idx) = monitors.iter().position(|m| m.bounds.contains(0, 0)).or((!monitors.is_empty()).then_some(0)) {
        monitors[primary_idx].primary = true;
    }
}

struct Probe;

impl Dispatch<WlRegistry, GlobalListContents> for Probe {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

struct OutputCollector {
    outputs: Vec<RawWlOutput>,
}

impl Dispatch<WlOutput, usize> for OutputCollector {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, &index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.get_mut(index) else { return };
        match event {
            wl_output::Event::Name { name } => out.name = name,
            wl_output::Event::Geometry { x, y, model, transform, .. } => {
                out.x = x;
                out.y = y;
                out.model = model;
                if let WEnum::Value(t) = transform {
                    out.transform = t;
                }
            }
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. } => {
                if flags.contains(wl_output::Mode::Current) {
                    out.current_mode = Some((width, height));
                } else if flags.contains(wl_output::Mode::Preferred) && out.preferred_mode.is_none() {
                    out.preferred_mode = Some((width, height));
                }
            }
            wl_output::Event::Scale { factor } if factor > 0 => out.scale = factor,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libwayshot_needs_xdg_output_3_or_later() {
        for version in [None, Some(0), Some(1), Some(2)] {
            assert!(!version_supported(version), "{version:?}");
        }
        for version in [Some(3), Some(4)] {
            assert!(version_supported(version), "{version:?}");
        }
    }

    #[test]
    fn registry_picks_highest_advertised_xdg_output_version() {
        let none = vec![("wl_output".into(), 4), ("wl_shm".into(), 1)];
        assert_eq!(xdg_output_version_in(&none), None);
        assert!(!version_supported(xdg_output_version_in(&none)));

        let wslg = vec![("wl_output".into(), 3), ("zxdg_output_manager_v1".into(), 2)];
        assert_eq!(xdg_output_version_in(&wslg), Some(2));
        assert!(!version_supported(xdg_output_version_in(&wslg)));

        let modern = vec![("zxdg_output_manager_v1".into(), 2), ("zxdg_output_manager_v1".into(), 3)];
        assert_eq!(xdg_output_version_in(&modern), Some(3));
        assert!(version_supported(xdg_output_version_in(&modern)));
    }

    #[test]
    fn the_reason_says_what_the_compositor_offers() {
        assert!(unsupported_reason(None).contains("does not offer it"));
        assert!(unsupported_reason(Some(1)).contains("offers version 1"));
        assert!(unsupported_reason(Some(2)).contains("offers version 2"));
    }

    #[test]
    fn wayland_is_detected_like_xcap_does() {
        assert!(xcap_uses_wayland(Some("wayland"), None));
        assert!(xcap_uses_wayland(None, Some("wayland-0")));
        assert!(xcap_uses_wayland(Some("x11"), Some("Wayland-1")));
        assert!(!xcap_uses_wayland(Some("x11"), Some("wl-1")));
        assert!(!xcap_uses_wayland(None, None));
    }

    #[test]
    fn wl_output_fallback_builds_upright_scaled_monitors() {
        let mut rdp = RawWlOutput::new(7);
        rdp.model = "rdp".into();
        rdp.x = 0;
        rdp.y = 0;
        rdp.current_mode = Some((3840, 2160));
        rdp.preferred_mode = Some((1920, 1080));
        rdp.scale = 2;

        let mut portrait = RawWlOutput::new(8);
        portrait.name = "WL-2".into();
        portrait.x = 1920;
        portrait.y = 0;
        portrait.current_mode = Some((1920, 1080));
        portrait.scale = 1;
        portrait.transform = Transform::_90;

        let inactive = RawWlOutput::new(9);

        let monitors = monitors_from_wl_outputs(&[inactive, rdp, portrait]);
        assert_eq!(monitors.len(), 2);

        assert_eq!(monitors[0].name, "rdp");
        assert!(monitors[0].primary);
        assert_eq!(monitors[0].scale_factor, 2.0);
        assert_eq!(monitors[0].bounds, PixelRect { x: 0, y: 0, width: 3840, height: 2160 });
        assert_eq!(monitors[0].logical, (0.0, 0.0, 1920.0, 1080.0));

        assert_eq!(monitors[1].name, "WL-2");
        assert!(!monitors[1].primary);
        assert_eq!(monitors[1].scale_factor, 1.0);
        assert_eq!(monitors[1].bounds, PixelRect { x: 1920, y: 0, width: 1080, height: 1920 });
        assert_eq!(monitors[1].logical, (1920.0, 0.0, 1080.0, 1920.0));
    }

    /// No xcap list (no X server, #1423): the compositor's outputs get the same geometry the xcap list gets. sway at 1.5x
    /// tells `wl_output` the scale 2 (it is an integer) and the mode 2560 x 1440, and xdg-output 1707 x 960 logical; the
    /// second output, 1920 x 1080 at 1.0, starts at 1707. The list then has the 1.5 scale and the one pixel grid.
    #[test]
    fn wl_output_monitors_get_the_xdg_output_geometry_the_xcap_list_gets() {
        use crate::sys::linux::geometry::{apply_wayland, Output};
        let mut a = RawWlOutput::new(1);
        a.name = "DP-1".into();
        a.current_mode = Some((2560, 1440));
        a.scale = 2;
        let mut b = RawWlOutput::new(2);
        b.name = "HDMI-A-1".into();
        b.x = 1707;
        b.current_mode = Some((1920, 1080));
        let mut monitors = monitors_from_wl_outputs(&[a, b]);
        // As `wl_output` alone has it: the integer scale, and logical sizes from it.
        assert_eq!(monitors[0].scale_factor, 2.0);
        assert_eq!(monitors[0].logical, (0.0, 0.0, 1280.0, 720.0));
        let outputs = [
            Output { name: "DP-1".into(), logical: (0, 0, 1707, 960), pixels: (2560, 1440) },
            Output { name: "HDMI-A-1".into(), logical: (1707, 0, 1920, 1080), pixels: (1920, 1080) },
        ];
        apply_wayland(&mut monitors, &outputs);
        assert_eq!((monitors[0].scale_factor, monitors[1].scale_factor), (1.5, 1.5));
        assert_eq!(monitors[0].logical, (0.0, 0.0, 1707.0, 960.0));
        assert_eq!(monitors[0].bounds, PixelRect { x: 0, y: 0, width: 2560, height: 1440 });
        assert_eq!(monitors[1].logical, (1707.0, 0.0, 1920.0, 1080.0));
        assert_eq!(monitors[1].bounds, PixelRect { x: 2561, y: 0, width: 2880, height: 1620 });
        // The names pair them with the outputs, and the first is the primary (it holds 0, 0).
        assert_eq!((monitors[0].name.as_str(), monitors[1].name.as_str()), ("DP-1", "HDMI-A-1"));
        assert!(monitors[0].primary && !monitors[1].primary);
    }
}
