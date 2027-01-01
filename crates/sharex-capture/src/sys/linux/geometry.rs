//! Where the monitors really are on Linux, over what xcap reports (#544).
//!
//! xcap reads XRandR and divides it by the scale, in whole units, so multiplying back misses by a pixel at fractional
//! scales. On Wayland that XRandR is Xwayland's, which a compositor may report in logical units (sway does) and then
//! gets divided a second time, by the largest scale of all outputs.
//!
//! - X11: `bounds` is the XRandR monitor's own rectangle, the one xcap grabs.
//! - Wayland: `logical` is each output's xdg-output rectangle and `bounds` puts all of them on one pixel grid at the
//!   largest output scale, as on macOS. Outputs at that scale keep their own pixels exactly.

use crate::{MonitorInfo, PixelRect};
use libwayshot_xcap::WayshotConnection;
use x11rb::connection::Connection as _;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::ConnectionExt as _;

/// One Wayland output: its xdg-output rectangle in logical units and its mode, upright.
#[derive(Clone, Debug)]
pub(crate) struct Output {
    pub name: String,
    pub logical: (i32, i32, u32, u32),
    pub pixels: (u32, u32),
}

impl Output {
    fn scale(&self) -> f64 {
        self.pixels.1 as f64 / self.logical.3.max(1) as f64
    }
}

/// One XRandR monitor: its RandR outputs, name and rectangle.
#[derive(Clone, Debug)]
pub(crate) struct XMonitor {
    pub outputs: Vec<u32>,
    pub name: String,
    pub rect: PixelRect,
}

/// The active XRandR monitors of `$DISPLAY` (Xwayland's in a Wayland session).
pub(crate) fn x_monitors() -> Option<Vec<XMonitor>> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let reply = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
    reply
        .monitors
        .into_iter()
        .map(|m| {
            // A monitor without a name (atom none) still has its rectangle.
            let name = conn.get_atom_name(m.name).ok().and_then(|c| c.reply().ok()).map(|r| String::from_utf8_lossy(&r.name).into_owned()).unwrap_or_default();
            let rect = PixelRect { x: m.x.into(), y: m.y.into(), width: m.width.into(), height: m.height.into() };
            Some(XMonitor { outputs: m.outputs, name, rect })
        })
        .collect()
}

/// The compositor's outputs, where libwayshot can list them without panicking.
pub(crate) fn wayland_outputs() -> Option<Vec<Output>> {
    let conn = wayland_client::Connection::connect_to_env().ok()?;
    super::wayland::wlr_screencopy::check_output_globals(&conn).ok()?;
    let wayshot = WayshotConnection::from_connection(conn).ok()?;
    let outputs = wayshot.get_all_outputs();
    Some(
        outputs
            .iter()
            .map(|o| {
                let r = &o.logical_region.inner;
                let (w, h) = (o.physical_size.width, o.physical_size.height);
                let turned = super::wayland::ext_copy::is_turned(o.transform);
                Output { name: o.name.clone(), logical: (r.position.x, r.position.y, r.size.width, r.size.height), pixels: if turned { (h, w) } else { (w, h) } }
            })
            .collect(),
    )
}

/// X11: each monitor's bounds are its XRandR rectangle, matched by RandR output id (xcap's monitor id).
pub(crate) fn apply_x11(infos: &mut [MonitorInfo], monitors: &[XMonitor]) {
    for info in infos {
        if let Some(m) = monitors.iter().find(|m| m.outputs.contains(&info.id)) {
            info.bounds = m.rect;
        }
    }
}

/// Wayland: gives each monitor its output's logical rectangle and its place on the grid at the largest scale, and
/// that scale, so `bounds` stays `logical * scale_factor` for what converts between them. Nothing changes unless every
/// monitor has its own output.
pub(crate) fn apply_wayland(infos: &mut [MonitorInfo], outputs: &[Output]) {
    let names: Vec<&str> = infos.iter().map(|m| m.name.as_str()).collect();
    let output_names: Vec<&str> = outputs.iter().map(|o| o.name.as_str()).collect();
    let Some(order) = super::wayland::wlr_screencopy::match_outputs(&names, &output_names) else { return };
    if order.iter().any(|&i| outputs[i].logical.2 == 0 || outputs[i].logical.3 == 0 || outputs[i].pixels.0 == 0 || outputs[i].pixels.1 == 0) {
        return;
    }
    let max = order.iter().map(|&i| outputs[i].scale()).fold(0.0f64, f64::max);
    let grid = |v: f64| (v * max).round();
    for (info, &i) in infos.iter_mut().zip(&order) {
        let o = &outputs[i];
        let (x, y, w, h) = o.logical;
        // An output at the grid's scale has its own pixel count, which the rounded logical size can miss by one.
        let (width, height) = if (o.scale() - max).abs() < 0.01 { o.pixels } else { (grid(w as f64) as u32, grid(h as f64) as u32) };
        info.bounds = PixelRect { x: grid(x as f64) as i32, y: grid(y as f64) as i32, width, height };
        info.logical = (x as f32, y as f32, w as f32, h as f32);
        info.scale_factor = max as f32;
    }
}

/// A rectangle in Xwayland's coordinates as desktop pixels: through the XRandR monitor that holds its centre (else the
/// nearest) and the desktop monitor of the same name, else of the same output id. Names come first: a Wayland monitor's id
/// is not a RandR output id, so the two numbers can meet by chance. Unchanged without such a pair.
///
/// Mutter at mixed scales places XWayland's monitors and windows on the desktop's grid but reports the monitors' sizes
/// unscaled. Rectangles stay as they are then: every monitor paired, every origin the same, not all at zero.
pub(crate) fn from_xwayland(rect: PixelRect, x_monitors: &[XMonitor], infos: &[MonitorInfo]) -> PixelRect {
    let (cx, cy) = (rect.x as i64 + rect.width as i64 / 2, rect.y as i64 + rect.height as i64 / 2);
    let distance = |r: &PixelRect| {
        let dx = (r.x as i64 - cx).max(cx - (r.right() as i64 - 1)).max(0);
        let dy = (r.y as i64 - cy).max(cy - (r.bottom() as i64 - 1)).max(0);
        dx * dx + dy * dy
    };
    let pairs: Vec<(PixelRect, PixelRect)> = x_monitors
        .iter()
        .filter(|x| x.rect.width > 0 && x.rect.height > 0)
        .filter_map(|x| {
            let named = infos.iter().find(|m| !x.name.is_empty() && m.name == x.name);
            named.or_else(|| infos.iter().find(|m| x.outputs.contains(&m.id))).map(|m| (x.rect, m.bounds))
        })
        .collect();
    let on_desktop_grid = pairs.len() == x_monitors.len()
        && pairs.iter().all(|(x, m)| (x.x, x.y) == (m.x, m.y))
        && pairs.iter().any(|(x, _)| (x.x, x.y) != (0, 0));
    if on_desktop_grid {
        return rect;
    }
    let Some((from, to)) = pairs.into_iter().min_by_key(|(x, _)| distance(x)) else { return rect };
    if from.width == 0 || from.height == 0 {
        return rect;
    }
    let (kx, ky) = (to.width as f64 / from.width as f64, to.height as f64 / from.height as f64);
    // Edges are converted, not sizes, so windows that touch still touch.
    let left = to.x as f64 + ((rect.x - from.x) as f64 * kx).round();
    let top = to.y as f64 + ((rect.y - from.y) as f64 * ky).round();
    let right = to.x as f64 + ((rect.right() - from.x) as f64 * kx).round();
    let bottom = to.y as f64 + ((rect.bottom() - from.y) as f64 * ky).round();
    PixelRect { x: left as i32, y: top as i32, width: (right - left) as u32, height: (bottom - top) as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: u32, name: &str, bounds: PixelRect) -> MonitorInfo {
        MonitorInfo { id, name: name.into(), primary: false, bounds, scale_factor: 1.25, logical: (0.0, 0.0, 1.0, 1.0) }
    }

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    fn output(name: &str, logical: (i32, i32, u32, u32), pixels: (u32, u32)) -> Output {
        Output { name: name.into(), logical, pixels }
    }

    /// Two 2560 x 1440 monitors at 1.5x: xcap's rounding gave 2559 x 1440 and a second origin of 2559.
    #[test]
    fn x11_bounds_are_the_xrandr_rectangles() {
        let mut infos = [info(60, "A", rect(0, 0, 2559, 1440)), info(61, "B", rect(2559, 0, 2559, 1440)), info(99, "?", rect(1, 2, 3, 4))];
        let x = [
            XMonitor { outputs: vec![61], name: "B".into(), rect: rect(2560, 0, 2560, 1440) },
            XMonitor { outputs: vec![60], name: "A".into(), rect: rect(0, 0, 2560, 1440) },
        ];
        apply_x11(&mut infos, &x);
        assert_eq!([infos[0].bounds, infos[1].bounds, infos[2].bounds], [rect(0, 0, 2560, 1440), rect(2560, 0, 2560, 1440), rect(1, 2, 3, 4)]);
    }

    /// Sway, 2560 x 1440 at 1.25 left of 1920 x 1080 at 1.0.
    #[test]
    fn wayland_mixed_scales_share_the_largest_scales_grid() {
        let mut infos = [info(1, "HEADLESS-2", rect(2048, 0, 1920, 1080)), info(2, "HEADLESS-1", rect(0, 0, 2048, 1151))];
        let outputs = [output("HEADLESS-1", (0, 0, 2048, 1152), (2560, 1440)), output("HEADLESS-2", (2048, 0, 1920, 1080), (1920, 1080))];
        apply_wayland(&mut infos, &outputs);
        assert_eq!(infos[0].logical, (2048.0, 0.0, 1920.0, 1080.0));
        assert_eq!(infos[0].bounds, rect(2560, 0, 2400, 1350));
        assert_eq!(infos[1].logical, (0.0, 0.0, 2048.0, 1152.0));
        assert_eq!(infos[1].bounds, rect(0, 0, 2560, 1440));
        assert_eq!((infos[0].scale_factor, infos[1].scale_factor), (1.25, 1.25));
    }

    #[test]
    fn wayland_keeps_the_pixels_of_a_fractional_output_and_leaves_unmatched_lists_alone() {
        // 2560 x 1440 at 1.5: logical 1707 x 960. One monitor and one output match whatever their names.
        let mut one = [info(1, "XWAYLAND0", rect(0, 0, 1, 1))];
        apply_wayland(&mut one, &[output("DP-1", (0, 0, 1707, 960), (2560, 1440))]);
        assert_eq!(one[0].bounds, rect(0, 0, 2560, 1440));
        let mut two = [info(1, "A", rect(0, 0, 10, 10)), info(2, "B", rect(10, 0, 10, 10))];
        apply_wayland(&mut two, &[output("A", (0, 0, 100, 100), (100, 100)), output("C", (100, 0, 100, 100), (100, 100))]);
        assert_eq!((two[0].bounds, two[1].bounds), (rect(0, 0, 10, 10), rect(10, 0, 10, 10)));
    }

    /// The first monitor's Wayland id is the second's RandR output.
    #[test]
    fn a_name_pairs_monitors_before_an_id_does() {
        let x = [XMonitor { outputs: vec![60], name: "B".into(), rect: rect(1920, 0, 1920, 1080) }];
        let infos = [info(60, "A", rect(0, 0, 1920, 1080)), info(61, "B", rect(1920, 0, 1920, 1080))];
        assert_eq!(from_xwayland(rect(2000, 10, 400, 300), &x, &infos), rect(2000, 10, 400, 300));
    }

    /// GNOME 48 at mixed scales: windows are shown where XWayland puts them. 1920 x 1200 at scale 1 left of
    /// 3840 x 2160 at scale 2 first.
    #[test]
    fn xwayland_rectangles_already_on_the_desktop_grid_stay() {
        let x = [
            XMonitor { outputs: vec![], name: "A".into(), rect: rect(0, 0, 1920, 1200) },
            XMonitor { outputs: vec![], name: "B".into(), rect: rect(3840, 0, 3840, 2160) },
        ];
        let infos = [info(1, "A", rect(0, 0, 3840, 2400)), info(2, "B", rect(3840, 0, 3840, 2160))];
        assert_eq!(from_xwayland(rect(500, 438, 300, 300), &x, &infos), rect(500, 438, 300, 300));
        assert_eq!(from_xwayland(rect(3940, 118, 400, 200), &x, &infos), rect(3940, 118, 400, 200));

        // The scales the other way round: 1920 x 1200 at scale 2 left of 1920 x 1080 at scale 1.
        let x = [
            XMonitor { outputs: vec![], name: "A".into(), rect: rect(0, 0, 1920, 1200) },
            XMonitor { outputs: vec![], name: "B".into(), rect: rect(1920, 0, 1920, 1080) },
        ];
        let infos = [info(1, "A", rect(0, 0, 1920, 1200)), info(2, "B", rect(1920, 0, 3840, 2160))];
        assert_eq!(from_xwayland(rect(500, 438, 300, 300), &x, &infos), rect(500, 438, 300, 300));
        assert_eq!(from_xwayland(rect(3940, 118, 400, 200), &x, &infos), rect(3940, 118, 400, 200));
    }

    #[test]
    fn xwayland_rectangles_move_onto_the_desktop_grid() {
        // Sway's Xwayland is in logical units: the desktop is 1.25 times that on the first monitor.
        let x = [
            XMonitor { outputs: vec![], name: "A".into(), rect: rect(0, 0, 2048, 1152) },
            XMonitor { outputs: vec![], name: "B".into(), rect: rect(2048, 0, 1920, 1080) },
        ];
        let infos = [info(1, "A", rect(0, 0, 2560, 1440)), info(2, "B", rect(2560, 0, 2400, 1350))];
        assert_eq!(from_xwayland(rect(100, 200, 400, 300), &x, &infos), rect(125, 250, 500, 375));
        assert_eq!(from_xwayland(rect(2048, 0, 960, 540), &x, &infos), rect(2560, 0, 1200, 675));
        assert_eq!(from_xwayland(rect(5, 6, 7, 8), &[], &infos), rect(5, 6, 7, 8));
        // Where Xwayland already uses the desktop's pixels nothing moves.
        let same = [XMonitor { outputs: vec![1], name: "A".into(), rect: rect(0, 0, 2560, 1440) }];
        assert_eq!(from_xwayland(rect(100, 200, 400, 300), &same, &infos), rect(100, 200, 400, 300));
    }
}
