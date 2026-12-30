//! KDE Plasma's window list and its active window. Wayland gives a client no way to ask, and KWin's D-Bus interface has no
//! call that lists windows with their places and stacking order or names the active one, but a KWin script sees all of it
//! (`workspace.stackingOrder`, `workspace.activeWindow`). So ShareX loads a short script, which calls back over D-Bus
//! with the answer, and unloads it again. Loading a script needs no permission in a desktop entry.
//!
//! Plasma 6 only. Plasma 5 has its scripts at another D-Bus path, so the call to run ours fails at once, and Region Capture
//! and the active window know X11 windows only; its scripts have no stacking order either.

use super::hyprland_ipc::Window;
use anyhow::{Context as _, bail, ensure};
use ashpd::zbus::{self, MessageStream};
use futures_lite::StreamExt as _;
use serde_json::Value;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How long the whole exchange may take, after which the capture goes on without KWin's answer.
const DEADLINE: Duration = Duration::from_secs(1);
/// More than any window list.
const REPORT_LIMIT: usize = 8 * 1024 * 1024;
const PATH: &str = "/ShareX/Windows";
const INTERFACE: &str = "com.getsharex.ShareX.Windows";
const SCRIPTING: &str = "org.kde.kwin.Scripting";

/// The start of every script: what is sent back, and one window at `f` as [`window`] reads it.
const DESCRIBE: &str = r#"
const found = [];
function describe(w, f) {
    const o = w.output.geometry;
    return {
        title: String(w.caption), class: String(w.resourceClass), pid: w.pid, id: String(w.internalId),
        monitor: String(w.output.name), rect: [f.x, f.y, f.width, f.height], output: [o.x, o.y, o.width, o.height]
    };
}
"#;

/// Finds the windows on screen, topmost first. Left out: minimized and hidden windows, those on another virtual desktop or
/// activity, the desktop itself, panels, notifications and on-screen displays.
const ON_SCREEN: &str = r#"
const stack = workspace.stackingOrder;
for (let i = stack.length - 1; i >= 0; i--) {
    const w = stack[i];
    if (!w || !w.output || w.deleted || w.minimized || w.hidden || w.desktopWindow || w.dock
        || w.notification || w.criticalNotification || w.onScreenDisplay) {
        continue;
    }
    const current = workspace.currentDesktopForScreen ? workspace.currentDesktopForScreen(w.output) : workspace.currentDesktop;
    if (!w.onAllDesktops && w.desktops.length > 0 && !w.desktops.some(d => d.id === current.id)) {
        continue;
    }
    if (w.activities.length > 0 && w.activities.indexOf(workspace.currentActivity) < 0) {
        continue;
    }
    found.push(describe(w, w.frameGeometry));
}
"#;

/// Finds the active window, whole and then without its title bar and borders. The desktop and the panels are windows to
/// KWin and can be the active one, but are not windows to capture.
const ACTIVE: &str = r#"
const active = workspace.activeWindow;

if (active && active.output && !active.desktopWindow && !active.dock) {
    found.push(describe(active, active.frameGeometry), describe(active, active.clientGeometry));
}
"#;

/// The windows on screen, topmost first. `None` when KWin does not answer in time.
pub(crate) fn windows() -> Option<Vec<Window>> {
    match exchange(ON_SCREEN).and_then(|report| parse(&report, true)) {
        Ok(windows) => Some(windows),
        Err(e) => {
            log::debug!("KWin's window list is not available: {e:#}");
            None
        }
    }
}

/// The active window, whole and then its client area: empty when KWin answers that there is none, `None` when it does not
/// answer in time.
pub(crate) fn active_window() -> Option<Vec<Window>> {
    match exchange(ACTIVE).and_then(|report| parse(&report, false)) {
        Ok(windows) => Some(windows),
        Err(e) => {
            log::debug!("KWin's active window is not available: {e:#}");

            None
        }
    }
}

/// Asks on a thread of its own, which also cleans up: a KWin that is slow to answer holds the capture for [`DEADLINE`]
/// at most, and its script is still unloaded.
fn exchange(script: &'static str) -> anyhow::Result<String> {
    let (send, receive) = std::sync::mpsc::channel();

    std::thread::Builder::new().name("kwin-windows".into()).spawn(move || {
        let _ = send.send(ask(script));
    })?;

    receive.recv_timeout(DEADLINE).map_err(|_| anyhow::anyhow!("KWin did not answer within {DEADLINE:?}"))?
}

/// One request from start to end: the script's report, with the script unloaded and its file removed.
fn ask(script: &str) -> anyhow::Result<String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?);
    let connection = futures_lite::future::block_on(async {
        zbus::connection::Builder::session().method_timeout(DEADLINE).build().await
    })
    .context("connecting to the session bus")?;
    let own = connection.unique_name().context("the session bus gave no name")?.to_string();
    // One script per request, so two captures at once do not unload each other's.
    let plugin = format!("sharex-windows-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let file = folder.join(format!("{plugin}.js"));
    write_script(&file, script, &own)?;

    let (send, receive) = std::sync::mpsc::channel();
    let (worker, worker_file, worker_plugin) = (connection.clone(), file.clone(), plugin.clone());
    let spawned = std::thread::Builder::new().name("kwin-script".into()).spawn(move || {
        let _ = send.send(futures_lite::future::block_on(run(&worker, &worker_file, &worker_plugin)));
    });
    let report = match spawned {
        Ok(_) => receive.recv_timeout(DEADLINE).unwrap_or_else(|_| Err(anyhow::anyhow!("KWin did not answer within {DEADLINE:?}"))),
        Err(e) => Err(e.into()),
    };
    futures_lite::future::block_on(async {
        let unloaded = connection.call_method(Some("org.kde.KWin"), "/Scripting", Some(SCRIPTING), "unloadScript", &plugin.as_str()).await;
        if let Err(e) = unloaded {
            log::debug!("cannot unload the KWin script: {e}");
        }
        // Ends the worker's wait, if it is still in one.
        let _ = connection.close().await;
    });
    let _ = std::fs::remove_file(&file);
    report
}

/// The script, in a new file only the user can read.
fn write_script(file: &Path, script: &str, own: &str) -> std::io::Result<()> {
    let send = format!("callDBus(\"{own}\", \"{PATH}\", \"{INTERFACE}\", \"Report\", JSON.stringify(found));\n");
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?;
    out.write_all(DESCRIBE.as_bytes())?;
    out.write_all(script.as_bytes())?;
    out.write_all(send.as_bytes())
}

/// Loads and starts the script, and waits for what it sends back.
async fn run(connection: &zbus::Connection, file: &Path, plugin: &str) -> anyhow::Result<String> {
    // Listening before the script runs, so its call cannot be missed.
    let mut messages = MessageStream::from(connection);
    let owner: String = connection
        .call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetNameOwner", &"org.kde.KWin")
        .await
        .context("KWin is not on the session bus")?
        .body()
        .deserialize()?;
    let file = file.to_str().context("XDG_RUNTIME_DIR is not UTF-8")?;
    let id: i32 = connection
        .call_method(Some("org.kde.KWin"), "/Scripting", Some(SCRIPTING), "loadScript", &(file, plugin))
        .await
        .context("loading the KWin script")?
        .body()
        .deserialize()?;
    ensure!(id >= 0, "KWin did not load the script");
    // Not `run` on `/Scripting/Script<id>`: the id is the number of scripts loaded, so after an unload it can be the one
    // of a script that is still there, and ours would never run. `start` runs every loaded script that isn't running yet.
    connection
        .call_method(Some("org.kde.KWin"), "/Scripting", Some(SCRIPTING), "start", &())
        .await
        .context("running the KWin script")?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let header = message.header();
        // Only KWin's call counts: anything on the bus can send to our name.
        if header.member().is_some_and(|m| m.as_str() == "Report")
            && header.path().is_some_and(|p| p.as_str() == PATH)
            && header.sender().is_some_and(|s| s.as_str() == owner)
        {
            return Ok(message.body().deserialize::<&str>()?.to_owned());
        }
    }
    bail!("the session bus closed before KWin answered")
}

/// The script's JSON as windows, with `clip` each cut to its own output as Hyprland's are.
fn parse(report: &str, clip: bool) -> anyhow::Result<Vec<Window>> {
    ensure!(report.len() <= REPORT_LIMIT, "KWin's window list is too long");
    let report: Value = serde_json::from_str(report).context("KWin's window list is not JSON")?;
    let windows = report.as_array().context("KWin's window list is not a list")?;

    Ok(windows.iter().filter_map(|w| window(w, clip)).collect())
}

fn window(w: &Value, clip: bool) -> Option<Window> {
    let numbers = |v: &Value| Some((v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?, v[3].as_f64()?));
    let (x, y, width, height) = numbers(&w["rect"])?;
    let (ox, oy, ow, oh) = numbers(&w["output"])?;
    let (mut left, mut top, mut right, mut bottom) = (x - ox, y - oy, x - ox + width, y - oy + height);
    if clip {
        (left, top, right, bottom) = (left.max(0.0), top.max(0.0), right.min(ow), bottom.min(oh));
    }
    if right <= left || bottom <= top {
        return None;
    }
    // `internalId` is a UUID, `{01234567-89ab-...}`: its first 64 bits stand for the window.
    let id: String = w["id"].as_str().unwrap_or_default().chars().filter(char::is_ascii_hexdigit).take(16).collect();
    Some(Window {
        title: w["title"].as_str().unwrap_or_default().to_owned(),
        class: w["class"].as_str().unwrap_or_default().to_owned(),
        pid: w["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
        handle: u64::from_str_radix(&id, 16).unwrap_or(0),
        monitor: w["monitor"].as_str()?.to_owned(),
        rect: (left, top, right - left, bottom - top),
        monitor_size: (ow, oh),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::linux::wayland::hyprland_ipc::to_desktop;

    /// As the script reports it: a panel-free desktop with a 1.25x laptop screen and a 1x monitor to its right.
    const REPORT: &str = r#"[
        {"title":"Dolphin","class":"org.kde.dolphin","pid":1200,"id":"{0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9}","monitor":"DP-1","rect":[3172,100,800,600],"output":[3072,0,1920,1080]},
        {"title":"Konsole","class":"org.kde.konsole","pid":1300,"id":"{11111111-2222-3333-4444-555555555555}","monitor":"eDP-1","rect":[-40,30.4,1137.6,600],"output":[0,0,3072,1728]},
        {"title":"Off","class":"x","pid":1,"id":"","monitor":"eDP-1","rect":[4000,0,10,10],"output":[0,0,3072,1728]}
    ]"#;

    #[test]
    fn reads_the_report_in_order_cut_to_each_output() {
        let windows = parse(REPORT, true).unwrap();
        assert_eq!(windows.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["Dolphin", "Konsole"]);
        assert_eq!((windows[0].pid, windows[0].handle, windows[0].class.as_str()), (1200, 0x0a1b_2c3d_4e5f_6071, "org.kde.dolphin"));
        assert_eq!(windows[0].rect, (100.0, 100.0, 800.0, 600.0));
        assert_eq!(windows[1].rect, (0.0, 30.4, 1097.6, 600.0));
        assert_eq!(to_desktop(&windows[1], (0, 0, 3840, 2160)), (0, 38, 1372, 750));
    }

    #[test]
    fn the_active_window_is_whole_where_it_reaches_onto_another_monitor() {
        let report = r#"[{"title":"Konsole","class":"org.kde.konsole","pid":1300,"id":"","monitor":"eDP-1","rect":[2872,-20,600,400],"output":[0,0,3072,1728]}]"#;
        let windows = parse(report, false).unwrap();
        assert_eq!(windows[0].rect, (2872.0, -20.0, 600.0, 400.0));
        assert_eq!(to_desktop(&windows[0], (0, 0, 3840, 2160)), (3590, -25, 750, 500));
    }

    #[test]
    fn refuses_what_is_not_a_window_list() {
        assert!(parse("", true).is_err());
        assert!(parse("{}", true).is_err());
        assert!(parse("[]", false).unwrap().is_empty());
        assert!(parse("[{\"title\":\"no geometry\"}]", true).unwrap().is_empty());
    }
}
