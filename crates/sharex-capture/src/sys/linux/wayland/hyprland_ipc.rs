//! Hyprland's IPC socket (`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`): the pointer position
//! (`j/cursorpos`) and the windows on screen (`j/monitors`, `j/clients`, `j/activewindow`), which Wayland gives no
//! client outside its own surfaces. Hyprland only, so it gets its own module (R003 §3.2). Read without starting a
//! process, with a short timeout so a busy compositor cannot hold up a capture.

use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(100);

/// More than any window list; a reply that long is cut off, fails to parse and counts as no answer.
const REPLY_LIMIT: u64 = 8 * 1024 * 1024;

/// The pointer in the compositor's logical layout coordinates, `None` outside Hyprland or when the socket does not
/// answer.
pub(crate) fn cursor_position() -> Option<(f64, f64)> {
    parse_cursorpos(&request("j/cursorpos")?)
}

fn request(command: &str) -> Option<String> {
    let path = socket_path(std::env::var_os("XDG_RUNTIME_DIR")?.into(), &std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?)?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    stream.write_all(command.as_bytes()).ok()?;
    let mut reply = Vec::new();
    stream.take(REPLY_LIMIT).read_to_end(&mut reply).ok()?;
    // A window title cut inside a character must not lose the whole list.
    Some(String::from_utf8_lossy(&reply).into_owned())
}

/// A window on screen, in its monitor's logical coordinates: clipped to the monitor in the window list, whole for the
/// active window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Window {
    pub title: String,
    pub class: String,
    pub pid: u32,
    pub handle: u64,
    /// The output's name, as in the monitor list.
    pub monitor: String,
    /// `(x, y, width, height)` from the monitor's top left corner.
    pub rect: (f64, f64, f64, f64),
    /// The monitor's logical size.
    pub monitor_size: (f64, f64),
}

/// The windows on screen, topmost first. `None` outside Hyprland or when the socket does not answer.
pub(crate) fn windows() -> Option<Vec<Window>> {
    parse_windows(&request("j/monitors")?, &request("j/clients")?)
}

/// A workspace by its `id`, as the C# app matches it, else by its name (Hyprland versions that report no `id`).
fn workspace_key(workspace: &Value) -> Option<String> {
    if let Some(id) = workspace["id"].as_i64() {
        // 0 is `specialWorkspace` when none is shown.
        return (id != 0).then(|| format!("id:{id}"));
    }
    workspace["name"].as_str().filter(|n| !n.is_empty()).map(|n| format!("name:{n}"))
}

/// `ParseHyprlandClients` of the C# cross-platform app: mapped windows on a workspace that is on screen, topmost first
/// ([`layer`]), each layer by `focusHistoryID` (the closest Hyprland has to Z order). Hidden ones (the other tabs of a
/// group) are left out.
fn parse_windows(monitors: &str, clients: &str) -> Option<Vec<Window>> {
    let monitors: Value = serde_json::from_str(monitors).ok()?;
    let clients: Value = serde_json::from_str(clients).ok()?;
    let (monitors, clients) = (monitors.as_array()?, clients.as_array()?);
    let shown = |kind: &str| -> Vec<String> { monitors.iter().filter_map(|m| workspace_key(&m[kind])).collect() };
    let (active, special) = (shown("activeWorkspace"), shown("specialWorkspace"));
    let on_screen: Vec<(&Value, Option<String>)> = clients
        .iter()
        .filter(|c| c["mapped"].as_bool() != Some(false) && c["hidden"].as_bool() != Some(true))
        .map(|c| (c, workspace_key(&c["workspace"])))
        .filter(|(c, w)| is_pinned(c) || w.as_ref().is_some_and(|w| active.contains(w) || special.contains(w)))
        .collect();
    let mut found: Vec<((bool, bool, u8, i64), Window)> = on_screen
        .iter()
        .filter_map(|(c, workspace)| {
            let fullscreen = on_screen.iter().find(|(other, w)| w == workspace && is_fullscreen(other)).map(|(other, _)| focus_order(other));
            let on_special = workspace.as_ref().is_some_and(|w| special.contains(w));
            Some(((!is_pinned(c), !on_special, layer(c, fullscreen), focus_order(c)), on_monitor(c, monitors, true)?))
        })
        .collect();
    found.sort_by_key(|(order, _)| *order);
    Some(found.into_iter().map(|(_, w)| w).collect())
}

fn is_pinned(client: &Value) -> bool {
    client["pinned"].as_bool() == Some(true)
}

/// Whether a window is maximized or fullscreen: `fullscreen` is a number, a yes or no in older versions.
fn is_fullscreen(client: &Value) -> bool {
    client["fullscreen"].as_bool().unwrap_or_else(|| client["fullscreen"].as_i64().is_some_and(|mode| mode > 0))
}

/// 0 for the window that had the focus last.
fn focus_order(client: &Value) -> i64 {
    client["focusHistoryID"].as_i64().unwrap_or(i64::MAX)
}

/// Where Hyprland draws a window among those of its workspace, 0 on top. Floating windows are above tiled ones, even a
/// focused one, and a fullscreen window (`fullscreen` is its [`focus_order`]) covers all but the floating windows
/// opened over it, which had the focus since. Across workspaces, pinned windows are on top, then the special workspace.
fn layer(client: &Value, fullscreen: Option<i64>) -> u8 {
    let floating = client["floating"].as_bool() == Some(true);
    if is_fullscreen(client) {
        1
    } else if floating && fullscreen.is_some_and(|f| focus_order(client) < f) {
        0
    } else if floating {
        2
    } else {
        3
    }
}

/// Every mapped window, whole, on any workspace, most recently focused first: `ParseHyprlandClients` without a
/// workspace filter, which the C# app uses for its Window menu. `None` outside Hyprland or without an answer.
pub(crate) fn all_windows() -> Option<Vec<Window>> {
    parse_all_windows(&request("j/monitors")?, &request("j/clients")?)
}

fn parse_all_windows(monitors: &str, clients: &str) -> Option<Vec<Window>> {
    let monitors: Value = serde_json::from_str(monitors).ok()?;
    let clients: Value = serde_json::from_str(clients).ok()?;
    let monitors = monitors.as_array()?;
    let mut found: Vec<(i64, Window)> = clients
        .as_array()?
        .iter()
        .filter(|c| c["mapped"].as_bool() == Some(true))
        .filter_map(|c| Some((c["focusHistoryID"].as_i64().unwrap_or(i64::MAX), on_monitor(c, monitors, false)?)))
        .collect();
    found.sort_by_key(|(focus, _)| *focus);
    Some(found.into_iter().map(|(_, w)| w).collect())
}

/// Picks the most recently focused window owned by `pid` with the exact non-empty `title`.
/// Expects `windows` to come from [`all_windows`] (mapped only, ordered by `focusHistoryID`).
pub(crate) fn select_own_window_handle(windows: &[Window], pid: u32, title: &str) -> Option<u64> {
    select_own_window_handle_inner(windows, pid, title, false)
}

/// Like [`select_own_window_handle`], also accepting the main window's ` - <percentage>%` upload progress suffix
/// (including locale decimal separators such as `,` and `U+066B`) so a changing percentage cannot strand a focus request.
pub(crate) fn select_own_window_handle_with_progress(windows: &[Window], pid: u32, base_title: &str) -> Option<u64> {
    select_own_window_handle_inner(windows, pid, base_title, true)
}

fn select_own_window_handle_inner(windows: &[Window], pid: u32, title: &str, allow_progress: bool) -> Option<u64> {
    if title.is_empty() {
        return None;
    }
    windows
        .iter()
        .find(|w| w.pid == pid && w.handle != 0 && (w.title == title || (allow_progress && w.title.strip_prefix(title).is_some_and(is_progress_suffix))))
        .map(|w| w.handle)
}

fn is_progress_suffix(rest: &str) -> bool {
    let Some(num) = rest.strip_prefix(" - ").and_then(|r| r.strip_suffix('%')) else {
        return false;
    };
    let (whole, frac) = match num.split_once(['.', ',', '\u{066B}']) {
        Some((w, f)) => (w, Some(f)),
        None => (num, None),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if let Some(f) = frac
        && (f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    whole.parse::<u32>().is_ok_and(|w| w < 100 || (w == 100 && frac.is_none_or(|f| f.bytes().all(|b| b == b'0'))))
}

/// Focuses a window by its address, switching to its workspace (`HyprlandDispatcher.Focus`): a Lua configuration
/// takes an `hl.dsp` expression, a classic one the `focuswindow` dispatcher.
pub(crate) fn focus(address: u64) -> bool {
    let ok = |command: String| request(&command).is_some_and(|r| r.trim() == "ok");
    ok(format!("/eval hl.dispatch(hl.dsp.focus({{ window = \"address:0x{address:x}\" }}))")) || ok(format!("/dispatch focuswindow address:0x{address:x}"))
}

/// A client of `j/clients` or `j/activewindow`, with `clip` cut to its monitor; `None` when nothing is left.
fn on_monitor(c: &Value, monitors: &[Value], clip: bool) -> Option<Window> {
    let m = monitors.iter().find(|m| m["id"].as_i64().is_some() && m["id"].as_i64() == c["monitor"].as_i64())?;
    let scale = m["scale"].as_f64().filter(|s| *s > 0.0)?;
    let (mut w, mut h) = (m["width"].as_f64()? / scale, m["height"].as_f64()? / scale);
    if m["transform"].as_i64().unwrap_or(0) % 2 == 1 {
        std::mem::swap(&mut w, &mut h);
    }
    let (x, y) = (c["at"][0].as_f64()? - m["x"].as_f64()?, c["at"][1].as_f64()? - m["y"].as_f64()?);
    let (mut left, mut top, mut right, mut bottom) = (x, y, x + c["size"][0].as_f64()?, y + c["size"][1].as_f64()?);
    if clip {
        (left, top, right, bottom) = (left.max(0.0), top.max(0.0), right.min(w), bottom.min(h));
    }
    if right <= left || bottom <= top {
        return None;
    }
    Some(Window {
        title: c["title"].as_str().unwrap_or_default().to_owned(),
        class: c["class"].as_str().unwrap_or_default().to_owned(),
        pid: c["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
        handle: c["address"].as_str().and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok()).unwrap_or(0),
        monitor: m["name"].as_str()?.to_owned(),
        rect: (left, top, right - left, bottom - top),
        monitor_size: (w, h),
    })
}

/// The focused window: `Some(None)` when Hyprland answers that there is none, `None` outside Hyprland or when the
/// socket does not answer.
pub(crate) fn active_window() -> Option<Option<Window>> {
    parse_active_window(&request("j/monitors")?, &request("j/activewindow")?)
}

fn parse_active_window(monitors: &str, window: &str) -> Option<Option<Window>> {
    let monitors: Value = serde_json::from_str(monitors).ok()?;
    let window: Value = serde_json::from_str(window).ok()?;
    // With nothing focused the reply is `{}`.
    // Whole, as C# captures it, even where it reaches onto another monitor.
    Some(on_monitor(window.as_object().map(|_| &window)?, monitors.as_array()?, false))
}

/// `window` in desktop pixels, `monitor` being its monitor's `(x, y, width, height)` there. Edges are converted, not
/// sizes, so windows that touch still touch.
pub(crate) fn to_desktop(window: &Window, monitor: (i32, i32, u32, u32)) -> (i32, i32, u32, u32) {
    let (kx, ky) = (monitor.2 as f64 / window.monitor_size.0, monitor.3 as f64 / window.monitor_size.1);
    let (x, y, w, h) = window.rect;
    let (left, top) = ((x * kx).round(), (y * ky).round());
    let (right, bottom) = (((x + w) * kx).round(), ((y + h) * ky).round());
    (monitor.0 + left as i32, monitor.1 + top as i32, (right - left) as u32, (bottom - top) as u32)
}

fn socket_path(runtime_dir: PathBuf, signature: &str) -> Option<PathBuf> {
    // The signature names a folder; anything that could leave it is not a signature.
    (!signature.is_empty() && !signature.contains('/') && signature != "..").then(|| runtime_dir.join("hypr").join(signature).join(".socket.sock"))
}

/// `{"x": 2341, "y": 1118}` (numbers may have a fraction).
fn parse_cursorpos(reply: &str) -> Option<(f64, f64)> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    Some((reply["x"].as_f64()?, reply["y"].as_f64()?))
}

/// Maps a logical layout point to desktop pixels through the monitor whose output contains it: `outputs[i]` is
/// monitor `i`'s output in logical coordinates and `bounds[i]` its desktop pixels `(x, y, width, height)`, both
/// upright. `None` when no output contains the point, or when an output's pixels are not an even scale of its logical
/// size (the two lists then disagree, and a guess would put the crosshair in the wrong place).
pub(crate) fn logical_to_desktop(point: (f64, f64), outputs: &[(f64, f64, f64, f64)], bounds: &[(i32, i32, u32, u32)]) -> Option<(i32, i32)> {
    if outputs.len() != bounds.len() {
        return None;
    }
    for (o, b) in outputs.iter().zip(bounds) {
        if o.2 <= 0.0 || o.3 <= 0.0 || b.2 == 0 || b.3 == 0 {
            return None;
        }
        let (sx, sy) = (b.2 as f64 / o.2, b.3 as f64 / o.3);
        // A pixel or two of rounding over the whole width or height.
        if (sx - sy).abs() > 3.0 / o.2.min(o.3) {
            return None;
        }
    }
    let (px, py) = point;
    let index = outputs.iter().position(|o| px >= o.0 && py >= o.1 && px < o.0 + o.2 && py < o.1 + o.3)?;
    let (o, b) = (outputs[index], bounds[index]);
    let x = b.0 as f64 + (px - o.0) * b.2 as f64 / o.2;
    let y = b.1 as f64 + (py - o.1) * b.3 as f64 / o.3;
    let x = (x.floor() as i32).clamp(b.0, b.0 + b.2 as i32 - 1);
    let y = (y.floor() as i32).clamp(b.1, b.1 + b.3 as i32 - 1);
    Some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cursorpos_replies() {
        assert_eq!(parse_cursorpos("{\n    \"x\": 2341,\n    \"y\": 1118\n}\n"), Some((2341.0, 1118.0)));
        assert_eq!(parse_cursorpos("{\"x\":-10.5,\"y\":3}"), Some((-10.5, 3.0)));
        assert_eq!(parse_cursorpos("unknown request"), None);
        assert_eq!(parse_cursorpos("{\"x\": nan, \"y\": 1}"), None);
    }

    #[test]
    fn socket_path_stays_in_the_runtime_folder() {
        assert_eq!(socket_path("/run/user/1000".into(), "abc_123"), Some(PathBuf::from("/run/user/1000/hypr/abc_123/.socket.sock")));
        assert_eq!(socket_path("/run/user/1000".into(), "../x"), None);
        assert_eq!(socket_path("/run/user/1000".into(), ".."), None);
        assert_eq!(socket_path("/run/user/1000".into(), ""), None);
    }

    #[test]
    fn maps_logical_points_at_every_scale() {
        // One 3840x2160 output at 1.25: 3072x1728 logical.
        let outputs = [(0.0, 0.0, 3072.0, 1728.0)];
        let bounds = [(0, 0, 3840, 2160)];
        assert_eq!(logical_to_desktop((2341.0, 1118.0), &outputs, &bounds), Some((2926, 1397)));
        assert_eq!(logical_to_desktop((3071.9, 1727.9), &outputs, &bounds), Some((3839, 2159)));
        assert_eq!(logical_to_desktop((3072.0, 0.0), &outputs, &bounds), None);
        // Scale 1 and 2 side by side: each output keeps its own scale in desktop pixels.
        let outputs = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1920.0, 1080.0)];
        let bounds = [(0, 0, 1920, 1080), (1920, 0, 3840, 2160)];
        assert_eq!(logical_to_desktop((100.0, 50.0), &outputs, &bounds), Some((100, 50)));
        assert_eq!(logical_to_desktop((1920.0 + 100.0, 50.0), &outputs, &bounds), Some((1920 + 200, 100)));
        // 2560x1600 at 1.5: 1707x1067 logical (rounded by the compositor), 2560x1600 pixels.
        let outputs = [(0.0, 0.0, 1707.0, 1067.0)];
        let bounds = [(0, 0, 2560, 1600)];
        assert_eq!(logical_to_desktop((853.5, 533.5), &outputs, &bounds), Some((1280, 800)));
        // A portrait output turned 90 degrees: both lists are upright.
        let outputs = [(0.0, 0.0, 1080.0, 1920.0)];
        let bounds = [(0, 0, 1080, 1920)];
        assert_eq!(logical_to_desktop((10.0, 1900.0), &outputs, &bounds), Some((10, 1900)));
    }

    #[test]
    fn refuses_lists_that_disagree() {
        // Pixels that are not an even scale of the logical size (a landscape monitor against a portrait output).
        assert_eq!(logical_to_desktop((10.0, 10.0), &[(0.0, 0.0, 1080.0, 1920.0)], &[(0, 0, 1920, 1080)]), None);
        assert_eq!(logical_to_desktop((10.0, 10.0), &[(0.0, 0.0, 100.0, 100.0)], &[]), None);
        assert_eq!(logical_to_desktop((10.0, 10.0), &[(0.0, 0.0, 0.0, 100.0)], &[(0, 0, 100, 100)]), None);
    }

    const MONITORS: &str = r#"[{"id":0,"name":"eDP-1","x":0,"y":0,"width":3840,"height":2160,"scale":1.25,"transform":0,
        "activeWorkspace":{"address":"s4:4","name":"s4:4"},"specialWorkspace":{"address":"","name":""}}]"#;

    fn client(workspace: &str, at: (i32, i32), size: (i32, i32), focus: i32, extra: &str) -> String {
        format!(r#"{{"address":"0x1f","mapped":true,"hidden":false,"workspace":{workspace},"at":[{},{}],"size":[{},{}],"monitor":0,"class":"c","title":"t{focus}","pid":7,"focusHistoryID":{focus}{extra}}}"#, at.0, at.1, size.0, size.1)
    }

    fn titles(monitors: &str, clients: &[String]) -> Vec<String> {
        parse_windows(monitors, &format!("[{}]", clients.join(","))).unwrap().into_iter().map(|w| w.title).collect()
    }

    #[test]
    fn lists_the_windows_on_screen_topmost_first() {
        let (shown, other) = (r#"{"name":"s4:4"}"#, r#"{"name":"s22:1"}"#);
        let clients = [
            client(shown, (0, 0), (10, 10), 3, ""),
            client(other, (0, 0), (10, 10), 0, ""),
            client(shown, (0, 0), (10, 10), 1, ""),
            client(other, (0, 0), (10, 10), 2, r#","pinned":true"#),
            client(shown, (0, 0), (10, 10), 4, r#","hidden":true"#).replace(r#""hidden":false,"#, ""),
            client(shown, (0, 0), (10, 10), 5, r#","mapped":false"#).replace(r#""mapped":true,"#, ""),
            client(shown, (5000, 0), (10, 10), 6, ""),
        ];
        assert_eq!(titles(MONITORS, &clients), ["t2", "t1", "t3"]);
    }

    #[test]
    fn pinned_and_floating_windows_are_above_tiled_ones() {
        let shown = r#"{"name":"s4:4"}"#;
        let clients = [
            client(shown, (0, 0), (100, 100), 0, r#","floating":false"#),
            client(shown, (0, 0), (100, 100), 2, r#","floating":true"#),
            client(shown, (0, 0), (100, 100), 5, r#","floating":true,"pinned":true"#),
            client(shown, (0, 0), (100, 100), 1, r#","floating":false"#),
        ];
        assert_eq!(titles(MONITORS, &clients), ["t5", "t2", "t0", "t1"]);
    }

    #[test]
    fn a_fullscreen_window_covers_all_but_what_was_opened_over_it() {
        let shown = r#"{"name":"s4:4"}"#;
        for fullscreen in ["2", "true"] {
            let clients = [
                client(shown, (0, 0), (100, 100), 0, r#","floating":true,"fullscreen":0"#),
                client(shown, (0, 0), (100, 100), 1, &format!(r#","floating":false,"fullscreen":{fullscreen}"#)),
                client(shown, (0, 0), (100, 100), 2, r#","floating":true,"fullscreen":false"#),
                client(shown, (0, 0), (100, 100), 3, r#","floating":false"#),
                client(shown, (0, 0), (100, 100), 4, r#","floating":true,"pinned":true"#),
            ];
            assert_eq!(titles(MONITORS, &clients), ["t4", "t0", "t1", "t2", "t3"]);
        }
    }

    #[test]
    fn the_special_workspace_is_above_the_active_one() {
        let monitors = MONITORS.replace(r#""address":"","name":"""#, r#""address":"special","name":"special""#);
        let (shown, special) = (r#"{"name":"s4:4"}"#, r#"{"name":"special"}"#);
        let clients = [
            client(shown, (0, 0), (100, 100), 0, r#","floating":true"#),
            client(shown, (0, 0), (100, 100), 1, r#","fullscreen":2"#),
            client(special, (0, 0), (100, 100), 2, r#","floating":false"#),
            client(special, (0, 0), (100, 100), 3, r#","floating":true"#),
        ];
        assert_eq!(titles(&monitors, &clients), ["t3", "t2", "t0", "t1"]);
    }

    #[test]
    fn matches_workspaces_by_id_where_hyprland_reports_it() {
        let monitors = r#"[{"id":0,"name":"A","x":0,"y":0,"width":100,"height":100,"scale":1,
            "activeWorkspace":{"id":2,"name":"web"},"specialWorkspace":{"id":0,"name":""}}]"#;
        let clients = [client(r#"{"id":2,"name":"renamed"}"#, (0, 0), (9, 9), 1, ""), client(r#"{"id":3,"name":"web"}"#, (0, 0), (9, 9), 2, "")];
        assert_eq!(titles(monitors, &clients), ["t1"]);
        assert_eq!(parse_windows("unknown request", "[]"), None);
    }

    #[test]
    fn converts_windows_to_desktop_pixels() {
        let shown = r#"{"name":"s4:4"}"#;
        // Side by side tiles, and one reaching past the right edge of the 3072x1728 logical monitor.
        let clients = [client(shown, (170, 30), (1137, 1342), 0, ""), client(shown, (1307, 30), (4000, 10), 1, "")];
        let found = parse_windows(MONITORS, &format!("[{}]", clients.join(","))).unwrap();
        assert_eq!((found[0].handle, found[0].pid, found[0].monitor.as_str()), (0x1f, 7, "eDP-1"));
        let a = to_desktop(&found[0], (0, 0, 3840, 2160));
        let b = to_desktop(&found[1], (0, 0, 3840, 2160));
        assert_eq!(a, (213, 38, 1421, 1677));
        assert_eq!(a.0 + a.2 as i32, b.0);
        assert_eq!(b.0 + b.2 as i32, 3840);
        assert_eq!(to_desktop(&found[0], (-3840, 0, 3840, 2160)).0, -3627);
    }

    #[test]
    fn reads_the_active_window() {
        let reply = client(r#"{"name":"s4:4"}"#, (170, 30), (1137, 1342), 0, "");
        let window = parse_active_window(MONITORS, &reply).unwrap().unwrap();
        assert_eq!((window.title.as_str(), to_desktop(&window, (0, 0, 3840, 2160))), ("t0", (213, 38, 1421, 1677)));
        let wide = client(r#"{"name":"s4:4"}"#, (-100, 30), (4000, 100), 0, "");
        let window = parse_active_window(MONITORS, &wide).unwrap().unwrap();
        assert_eq!(to_desktop(&window, (0, 0, 3840, 2160)), (-125, 38, 5000, 125));
        assert_eq!(parse_active_window(MONITORS, "{}"), Some(None));
        assert_eq!(parse_active_window(MONITORS, "unknown request"), None);
    }

    #[test]
    fn lists_every_mapped_window_for_the_window_menu() {
        let clients = format!(
            "[{},{},{},{}]",
            client(r#"{"name":"s22:1"}"#, (-50, 0), (100, 100), 2, ""),
            client(r#"{"name":"s4:4"}"#, (0, 0), (10, 10), 1, ""),
            client(r#"{"name":"s4:4"}"#, (0, 0), (10, 10), 0, "").replace(r#""mapped":true"#, r#""mapped":false"#),
            client(r#"{"name":"s4:4"}"#, (0, 0), (10, 10), 3, "").replace(r#""mapped":true,"#, ""),
        );
        let found = parse_all_windows(MONITORS, &clients).unwrap();
        assert_eq!(found.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
        assert_eq!(found[1].rect, (-50.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn selects_only_exact_mapped_window_of_own_process() {
        let win = |pid, title: &str, handle| Window {
            title: title.into(),
            class: "ShareX".into(),
            pid,
            handle,
            monitor: "eDP-1".into(),
            rect: (0.0, 0.0, 800.0, 600.0),
            monitor_size: (1920.0, 1080.0),
        };
        let windows = [
            win(99, "ShareX", 0x11),
            win(42, "ShareX Toast", 0x22),
            win(42, "sharex", 0x33),
            win(42, "ShareX", 0),
            win(42, "ShareX", 0x44),
            win(42, "ShareX", 0x55),
        ];
        assert_eq!(select_own_window_handle(&windows, 42, "ShareX"), Some(0x44));
        assert_eq!(select_own_window_handle(&windows, 42, "ShareX Settings"), None);
        assert_eq!(select_own_window_handle(&windows, 42, ""), None);
        assert_eq!(select_own_window_handle(&windows, 100, "ShareX"), None);
    }

    #[test]
    fn parse_all_windows_excludes_unmapped_own_window_before_selection() {
        let clients = format!(
            "[{},{}]",
            client(r#"{"name":"s4:4"}"#, (0, 0), (100, 100), 0, "").replace(r#""mapped":true"#, r#""mapped":false"#).replace(r#""t0""#, r#""ShareX""#).replace(r#""0x1f""#, r#""0x10""#),
            client(r#"{"name":"s71:2"}"#, (0, 0), (100, 100), 1, "").replace(r#""t1""#, r#""ShareX""#).replace(r#""0x1f""#, r#""0x20""#),
        );
        let found = parse_all_windows(MONITORS, &clients).unwrap();
        assert_eq!(select_own_window_handle(&found, 7, "ShareX"), Some(0x20));
    }

    #[test]
    fn progress_suffix_matcher_accepts_only_valid_upload_percentages() {
        let win = |pid, title: &str, handle| Window {
            title: title.into(),
            class: "ShareX".into(),
            pid,
            handle,
            monitor: "eDP-1".into(),
            rect: (0.0, 0.0, 800.0, 600.0),
            monitor_size: (1920.0, 1080.0),
        };
        let base = "ShareX Rust 0.5.0 Dev";
        for ok in [
            "ShareX Rust 0.5.0 Dev",
            "ShareX Rust 0.5.0 Dev - 0.0%",
            "ShareX Rust 0.5.0 Dev - 42.5%",
            "ShareX Rust 0.5.0 Dev - 42,5%",
            "ShareX Rust 0.5.0 Dev - 42\u{066B}5%",
            "ShareX Rust 0.5.0 Dev - 100.0%",
        ] {
            let ws = [win(42, ok, 0x77)];
            assert_eq!(select_own_window_handle_with_progress(&ws, 42, base), Some(0x77), "expected match for {ok}");
            assert_eq!(select_own_window_handle_with_progress(&ws, 99, base), None, "wrong pid must not match {ok}");
        }
        // Exact matcher still rejects progress suffixes (used by settings windows).
        assert_eq!(select_own_window_handle(&[win(42, "ShareX Rust 0.5.0 Dev - 42.5%", 0x77)], 42, base), None);
        for bad in [
            "ShareX Rust 0.5.0 Dev - 100.1%",
            "ShareX Rust 0.5.0 Dev - 101%",
            "ShareX Rust 0.5.0 Dev - 42.%",
            "ShareX Rust 0.5.0 Dev - abc%",
            "ShareX Rust 0.5.0 Dev - 42.5% extra",
            "ShareX Rust 0.5.0 Dev - Debug log",
            "ShareX Toast",
        ] {
            assert_eq!(select_own_window_handle_with_progress(&[win(42, bad, 0x77)], 42, base), None, "must reject {bad}");
        }
    }
}
