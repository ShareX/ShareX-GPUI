//! Non-interactive Linux desktop health checks for `sharex --diagnose`.
//!
//! Every check in this module is strictly read-only: it reads properties, introspects D-Bus objects,
//! lists Wayland registry globals, queries X11 extensions, and reads portal configuration files on disk.
//! It never opens a portal session, never triggers a permission prompt, never captures a frame, never
//! starts a recording, and never writes to disk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", test))]
use std::sync::mpsc;
use std::time::Duration;
#[cfg(any(target_os = "linux", test))]
use std::time::Instant;

/// Per-probe wall-clock timeout so a hung compositor, D-Bus daemon, or portal cannot stall `--diagnose`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Which desktop interfaces `sharex --diagnose` inspects on the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeTarget {
    pub is_wayland: bool,
    pub is_x11: bool,
    pub is_kde: bool,
    pub is_sandboxed: bool,
    /// `XDG_CURRENT_DESKTOP` as reported by the session (may be colon-separated).
    pub desktop: String,
}

/// Complete Linux health snapshot gathered for `sharex --diagnose`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinuxHealthReport {
    pub wayland: WaylandProbe,
    pub portal: PortalProbe,
    pub kwin_screenshot2: KwinProbe,
    pub kde_entry: KdeEntryProbe,
    pub window_list: WindowListSource,
    pub x11: X11Probe,
}

/// A single Wayland global advertised by the compositor's `wl_registry`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WaylandGlobal {
    pub interface: String,
    pub version: u32,
}

/// Outcome of probing the Wayland compositor's registry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WaylandProbe {
    #[default]
    NotApplicable,
    Probed(Vec<WaylandGlobal>),
    TimedOut,
    Failed(String),
}

impl WaylandProbe {
    /// Interface names only, suitable for feeding into `sharex_session::SessionProfile::wayland_globals`.
    pub fn interface_names(&self) -> Option<Vec<String>> {
        match self {
            WaylandProbe::Probed(globals) => Some(globals.iter().map(|g| g.interface.clone()).collect()),
            _ => None,
        }
    }
}

/// Outcome of checking `org.freedesktop.portal.Desktop` and its configuration files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalProbe {
    pub service: PortalServiceStatus,
    pub screenshot: PortalInterfaceStatus,
    pub screencast: ScreenCastStatus,
    pub global_shortcuts: PortalInterfaceStatus,
    pub config: PortalConfigInfo,
}

/// Whether `org.freedesktop.portal.Desktop` answers on the session D-Bus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalServiceStatus {
    #[default]
    NotApplicable,
    /// The service already has a bus owner and answered read-only queries.
    Running,
    /// Not currently running on the session bus, but listed in `ListActivatableNames`.
    /// Not started by `--diagnose` to avoid launching services needlessly.
    NotRunningActivatable,
    /// Neither running nor listed as activatable on the session bus.
    NotInstalled,
    TimedOut,
    Failed(String),
}

/// Version status of a portal interface (`Screenshot`, `GlobalShortcuts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalInterfaceStatus {
    #[default]
    NotChecked,
    Present { version: Option<u32> },
    Absent,
    Failed(String),
}

/// Version and read-only capability properties of `org.freedesktop.portal.ScreenCast`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScreenCastStatus {
    #[default]
    NotChecked,
    Present(ScreenCastCapabilities),
    Absent,
    Failed(String),
}

/// Properties read from `org.freedesktop.portal.ScreenCast`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenCastCapabilities {
    pub version: Option<u32>,
    pub available_source_types: Option<u32>,
    pub available_cursor_modes: Option<u32>,
}

impl ScreenCastCapabilities {
    /// Whether the portal version supports remembering ScreenCast permission (`persist_mode`, v4+).
    pub fn can_remember_permission(&self) -> Option<bool> {
        self.version.map(screencast_supports_persistence)
    }
}

/// Portal backend configuration read from `portals.conf` and installed `.portal` files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalConfigInfo {
    /// The `portals.conf` files for the session's desktop, the one that counts most first.
    pub config_files: Vec<PortalConfigFile>,
    /// Installed `.portal` backend names (file stems, sorted).
    pub installed_backends: Vec<String>,
    /// Resolved backend for `org.freedesktop.impl.portal.Screenshot`.
    pub screenshot_backend: PortalBackendResolution,
    /// Resolved backend for `org.freedesktop.impl.portal.ScreenCast`.
    pub screencast_backend: PortalBackendResolution,
    /// Resolved backend for `org.freedesktop.impl.portal.GlobalShortcuts`.
    pub global_shortcuts_backend: PortalBackendResolution,
}

/// A `portals.conf` file that the portal goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalConfigFile {
    /// Its path, with `$HOME` shortened to `~`.
    pub path: String,
    /// `default=...` entry from `[preferred]`, if present.
    pub default_backends: Vec<String>,
}

/// What made the portal choose a backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// A `portals.conf` names it, or takes any.
    Configured,
    /// Its `.portal` file names the desktop (`UseIn=`).
    UseIn,
    /// The GTK backend, which is taken when nothing else is found.
    LastResort,
}

/// Which `.portal` backend handles a given portal interface according to `portals.conf` / `.portal` files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalBackendResolution {
    #[default]
    Unresolved,
    /// Explicitly disabled via `none` in `portals.conf`.
    Disabled,
    /// Matched an installed `.portal` file by name (e.g. `hyprland`, `kde`, `gnome`, `wlr`).
    Resolved { backend: String, by: BackendChoice },
    /// Configured in `portals.conf`, but none of the listed backends is installed for this interface.
    ConfiguredMissing { configured: Vec<String> },
}

/// Outcome of checking `org.kde.KWin.ScreenShot2` on the session bus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KwinProbe {
    #[default]
    NotApplicable,
    Sandboxed,
    Present { version: Option<u32> },
    Absent(String),
    TimedOut,
    Failed(String),
}

/// Whether a desktop entry lets KWin give this program direct screenshots. Only read: `--diagnose` never writes one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KdeEntryProbe {
    #[default]
    NotApplicable,
    /// An installed entry names this program and the interface.
    Installed,
    /// A package's program, whose own entry is missing or does not allow it. ShareX writes none for a package.
    PackageEntryMissing,
    /// An installed entry names this program but does not allow it, or is hidden. ShareX leaves it at that.
    NotAllowed,
    /// An AppImage or `.tar.gz`: ShareX writes a temporary entry while it runs.
    Temporary,
    TimedOut,
    Failed(String),
}

/// Where Region Capture gets the windows it snaps to. Chosen from the session alone: no window is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowListSource {
    Hyprland,
    Kde,
    Sway,
    /// The X server's list, which on Wayland holds X11 (Xwayland) windows only.
    #[default]
    X11,
}

/// Outcome of checking the X11 server on an X11 session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum X11Probe {
    #[default]
    NotApplicable,
    Connected { mit_shm: bool },
    TimedOut,
    Failed(String),
}

/// Parsed `[preferred]` section of a `portals.conf` file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedPortalsConf {
    pub default: Vec<String>,
    pub interfaces: BTreeMap<String, Vec<String>>,
}

/// Parsed `[portal]` section of a `<name>.portal` file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalFileEntry {
    /// File stem (e.g. `"hyprland"` for `hyprland.portal`).
    pub name: String,
    pub dbus_name: Option<String>,
    pub interfaces: Vec<String>,
    pub use_in: Vec<String>,
}

/// Minimum `org.freedesktop.portal.ScreenCast` interface version that supports `persist_mode`.
pub const SCREENCAST_PERSIST_MIN_VERSION: u32 = 4;

/// Whether `org.freedesktop.portal.ScreenCast` `version` supports remembering permission (`persist_mode`).
pub fn screencast_supports_persistence(version: u32) -> bool {
    version >= SCREENCAST_PERSIST_MIN_VERSION
}

/// Decodes the `AvailableSourceTypes` bitmask from `org.freedesktop.portal.ScreenCast`.
/// Spec values: 1 = monitor, 2 = window, 4 = virtual.
pub fn decode_source_types(mask: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if mask & 1 != 0 {
        out.push("monitor");
    }
    if mask & 2 != 0 {
        out.push("window");
    }
    if mask & 4 != 0 {
        out.push("virtual");
    }
    out
}

/// Decodes the `AvailableCursorModes` bitmask from `org.freedesktop.portal.ScreenCast`.
/// Spec values: 1 = hidden, 2 = embedded, 4 = metadata.
pub fn decode_cursor_modes(mask: u32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if mask & 1 != 0 {
        out.push("hidden");
    }
    if mask & 2 != 0 {
        out.push("embedded");
    }
    if mask & 4 != 0 {
        out.push("metadata");
    }
    out
}

/// Replaces the `$HOME` directory with `~` wherever `text`, a path or a message, names it, so user names are never
/// printed in diagnostics.
pub fn shorten_home(text: &str, home: Option<&str>) -> String {
    let home = home.unwrap_or_default().trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return text.to_string();
    }
    // `/home/alice2` and `/mnt/home/alice` are other folders.
    let in_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices(home) {
        let end = at + home.len();
        if !text[..at].ends_with(|c| in_name(c) || c == '.') && !text[end..].starts_with(in_name) {
            out.push_str(&text[copied..at]);
            out.push('~');
            copied = end;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Parses a `portals.conf` file's `[preferred]` section.
pub fn parse_portals_conf(text: &str) -> ParsedPortalsConf {
    let mut parsed = ParsedPortalsConf::default();
    let mut in_preferred = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_preferred = line == "[preferred]";
            continue;
        }
        if !in_preferred {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let entries = split_semicolon_list(value);
        if key == "default" {
            parsed.default = entries;
        } else if !key.is_empty() {
            parsed.interfaces.insert(key.to_string(), entries);
        }
    }
    parsed
}

/// Parses a `<name>.portal` file's `[portal]` section.
pub fn parse_portal_file(name: &str, text: &str) -> PortalFileEntry {
    let mut entry = PortalFileEntry { name: name.to_string(), ..Default::default() };
    let mut in_portal = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_portal = line == "[portal]";
            continue;
        }
        if !in_portal {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "DBusName" if !value.is_empty() => entry.dbus_name = Some(value.to_string()),
            "Interfaces" => entry.interfaces = split_semicolon_list(value),
            "UseIn" => entry.use_in = split_semicolon_list(value),
            _ => {}
        }
    }
    entry
}

fn split_semicolon_list(value: &str) -> Vec<String> {
    value.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// The names of a session's desktops (`XDG_CURRENT_DESKTOP`) in lower case, the first one first.
fn desktop_names(desktop: &str) -> Vec<String> {
    desktop.split(':').map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase).collect()
}

/// The folders that can hold a `portals.conf`, in the order defined by `portals.conf(5)`.
pub fn portals_conf_dirs(
    config_home: Option<&Path>,
    config_dirs: &[PathBuf],
    data_home: Option<&Path>,
    data_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(ch) = config_home {
        push_dir(ch.join("xdg-desktop-portal"));
    }
    for d in config_dirs {
        push_dir(d.join("xdg-desktop-portal"));
    }
    push_dir(PathBuf::from("/etc/xdg-desktop-portal"));
    if let Some(dh) = data_home {
        push_dir(dh.join("xdg-desktop-portal"));
    }
    for d in data_dirs {
        push_dir(d.join("xdg-desktop-portal"));
    }
    push_dir(PathBuf::from("/usr/share/xdg-desktop-portal"));
    dirs
}

/// The names a `portals.conf` can have for a desktop. Only the first that a folder has counts.
pub fn portals_conf_names(desktop: &str) -> Vec<String> {
    desktop_names(desktop).iter().map(|name| format!("{name}-portals.conf")).chain(["portals.conf".into()]).collect()
}

/// Finds the backend of each interface as xdg-desktop-portal does (`xdp_portal_config_find`): by the `portals.conf`
/// files one after another, then by the desktops that the installed `.portal` files name, and at last the GTK one.
/// Before version 1.21 it read the first `portals.conf` only.
pub fn resolve_portal_config(confs: &[(String, ParsedPortalsConf)], desktop: &str, installed: &[PortalFileEntry]) -> PortalConfigInfo {
    let desktops = desktop_names(desktop);
    let mut installed_backends: Vec<String> = installed.iter().map(|p| p.name.clone()).collect();
    installed_backends.sort();
    // Those for this desktop first.
    let used_in = |p: &PortalFileEntry, desktop: &str| p.use_in.iter().any(|u| u.eq_ignore_ascii_case(desktop));
    let mut entries: Vec<&PortalFileEntry> = installed.iter().collect();
    entries.sort_by_key(|p| (desktops.iter().position(|d| used_in(p, d)).unwrap_or(usize::MAX), &p.name));

    let resolve_iface = |impl_iface: &str| -> PortalBackendResolution {
        let able: Vec<&PortalFileEntry> = entries.iter().copied().filter(|p| p.interfaces.iter().any(|i| i == impl_iface)).collect();
        let resolved = |p: &PortalFileEntry, by| PortalBackendResolution::Resolved { backend: p.name.clone(), by };
        let mut configured: Vec<String> = Vec::new();
        for (_, conf) in confs {
            let own = conf.interfaces.get(impl_iface);
            if own.unwrap_or(&conf.default).iter().any(|name| name == "none") {
                return PortalBackendResolution::Disabled;
            }
            for names in own.into_iter().chain([&conf.default]) {
                for name in names {
                    let found = able.iter().find(|p| name == "*" || p.name == *name);
                    if let Some(found) = found {
                        return resolved(found, BackendChoice::Configured);
                    }
                    if !configured.contains(name) {
                        configured.push(name.clone());
                    }
                }
            }
        }
        if let Some(found) = able.iter().find(|p| desktops.iter().any(|d| used_in(p, d))) {
            return resolved(found, BackendChoice::UseIn);
        }
        if let Some(gtk) = able.iter().find(|p| p.dbus_name.as_deref() == Some("org.freedesktop.impl.portal.desktop.gtk")) {
            return resolved(gtk, BackendChoice::LastResort);
        }
        if configured.is_empty() { PortalBackendResolution::Unresolved } else { PortalBackendResolution::ConfiguredMissing { configured } }
    };

    PortalConfigInfo {
        config_files: confs.iter().map(|(path, conf)| PortalConfigFile { path: path.clone(), default_backends: conf.default.clone() }).collect(),
        installed_backends,
        screenshot_backend: resolve_iface("org.freedesktop.impl.portal.Screenshot"),
        screencast_backend: resolve_iface("org.freedesktop.impl.portal.ScreenCast"),
        global_shortcuts_backend: resolve_iface("org.freedesktop.impl.portal.GlobalShortcuts"),
    }
}

/// Checks whether D-Bus introspection XML declares `interface` (e.g. `org.kde.KWin.ScreenShot2`).
pub fn introspection_has_interface(xml: &str, interface: &str) -> bool {
    let double = format!("name=\"{interface}\"");
    let single = format!("name='{interface}'");
    xml.contains(&double) || xml.contains(&single)
}

/// Runs `work` on a short-lived worker thread and waits until `deadline`. If the worker stalls past
/// `deadline`, returns `Err(Timeout)` without joining so a hung socket never blocks `--diagnose`.
#[cfg(any(target_os = "linux", test))]
fn spawn_timed<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<mpsc::Receiver<T>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .ok()?;
    Some(rx)
}

#[cfg(any(target_os = "linux", test))]
enum TimedRecv<T> {
    Ready(T),
    TimedOut,
    Disconnected,
}

#[cfg(any(target_os = "linux", test))]
fn recv_until<T>(rx: mpsc::Receiver<T>, deadline: Instant) -> TimedRecv<T> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(remaining) {
        Ok(value) => TimedRecv::Ready(value),
        Err(mpsc::RecvTimeoutError::Timeout) => TimedRecv::TimedOut,
        Err(mpsc::RecvTimeoutError::Disconnected) => TimedRecv::Disconnected,
    }
}

/// Probes the running Linux desktop without triggering permission prompts, captures, recordings, or file writes.
/// On non-Linux targets this returns an empty report.
pub fn probe_linux_health(target: &ProbeTarget) -> LinuxHealthReport {
    #[cfg(target_os = "linux")]
    {
        linux::probe(target)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = target;
        LinuxHealthReport::default()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use ashpd::zbus;
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::{Connection, Dispatch, QueueHandle};

    const PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
    const IFACE_SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
    const IFACE_SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
    const IFACE_GLOBAL_SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
    const KWIN_BUS_NAME: &str = "org.kde.KWin";
    const KWIN_SCREENSHOT2_PATH: &str = "/org/kde/KWin/ScreenShot2";
    const KWIN_SCREENSHOT2_IFACE: &str = "org.kde.KWin.ScreenShot2";

    pub(super) fn probe(target: &ProbeTarget) -> LinuxHealthReport {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let home = std::env::var("HOME").ok();

        let wayland_rx = if target.is_wayland {
            spawn_timed("diag-wayland", probe_wayland_globals)
        } else {
            None
        };
        let portal_rx = spawn_timed("diag-portal", || probe_portal_dbus(PROBE_TIMEOUT));
        let kwin_rx = if target.is_wayland && target.is_kde && !target.is_sandboxed {
            spawn_timed("diag-kwin", || probe_kwin_screenshot2(PROBE_TIMEOUT))
        } else {
            None
        };
        let kde_entry_rx = if target.is_wayland && target.is_kde && !target.is_sandboxed {
            spawn_timed("diag-kde-entry", crate::sys::linux::wayland::kwin_entry::probe)
        } else {
            None
        };
        let x11_rx = if target.is_x11 {
            spawn_timed("diag-x11", probe_x11)
        } else {
            None
        };

        // Read-only local config inspection runs on this thread while the socket probes run in parallel.
        let portal_config = probe_portal_config(&target.desktop, home.as_deref());

        let wayland = if !target.is_wayland {
            WaylandProbe::NotApplicable
        } else if let Some(rx) = wayland_rx {
            match recv_until(rx, deadline) {
                TimedRecv::Ready(Ok(globals)) => WaylandProbe::Probed(globals),
                TimedRecv::Ready(Err(err)) => WaylandProbe::Failed(shorten_home(&err, home.as_deref())),
                TimedRecv::TimedOut => WaylandProbe::TimedOut,
                TimedRecv::Disconnected => WaylandProbe::Failed("probe thread ended unexpectedly".into()),
            }
        } else {
            WaylandProbe::Failed("could not start Wayland probe thread".into())
        };

        let mut portal = if let Some(rx) = portal_rx {
            match recv_until(rx, deadline) {
                TimedRecv::Ready(mut p) => {
                    sanitize_portal_probe(&mut p, home.as_deref());
                    p
                }
                TimedRecv::TimedOut => PortalProbe {
                    service: PortalServiceStatus::TimedOut,
                    ..Default::default()
                },
                TimedRecv::Disconnected => PortalProbe {
                    service: PortalServiceStatus::Failed("probe thread ended unexpectedly".into()),
                    ..Default::default()
                },
            }
        } else {
            PortalProbe {
                service: PortalServiceStatus::Failed("could not start portal probe thread".into()),
                ..Default::default()
            }
        };
        portal.config = portal_config;

        let kwin_screenshot2 = if !target.is_wayland || !target.is_kde {
            KwinProbe::NotApplicable
        } else if target.is_sandboxed {
            KwinProbe::Sandboxed
        } else if let Some(rx) = kwin_rx {
            match recv_until(rx, deadline) {
                TimedRecv::Ready(mut k) => {
                    if let KwinProbe::Failed(msg) | KwinProbe::Absent(msg) = &mut k {
                        *msg = shorten_home(msg, home.as_deref());
                    }
                    k
                }
                TimedRecv::TimedOut => KwinProbe::TimedOut,
                TimedRecv::Disconnected => KwinProbe::Failed("probe thread ended unexpectedly".into()),
            }
        } else {
            KwinProbe::Failed("could not start KWin probe thread".into())
        };

        let kde_entry = if !target.is_wayland || !target.is_kde || target.is_sandboxed {
            KdeEntryProbe::NotApplicable
        } else if let Some(rx) = kde_entry_rx {
            match recv_until(rx, deadline) {
                TimedRecv::Ready(Ok(entry)) => entry,
                TimedRecv::Ready(Err(err)) => KdeEntryProbe::Failed(shorten_home(&err.to_string(), home.as_deref())),
                TimedRecv::TimedOut => KdeEntryProbe::TimedOut,
                TimedRecv::Disconnected => KdeEntryProbe::Failed("probe thread ended unexpectedly".into()),
            }
        } else {
            KdeEntryProbe::Failed("could not start desktop entry probe thread".into())
        };

        let x11 = if !target.is_x11 {
            X11Probe::NotApplicable
        } else if let Some(rx) = x11_rx {
            match recv_until(rx, deadline) {
                TimedRecv::Ready(Ok(mit_shm)) => X11Probe::Connected { mit_shm },
                TimedRecv::Ready(Err(err)) => X11Probe::Failed(shorten_home(&err, home.as_deref())),
                TimedRecv::TimedOut => X11Probe::TimedOut,
                TimedRecv::Disconnected => X11Probe::Failed("probe thread ended unexpectedly".into()),
            }
        } else {
            X11Probe::Failed("could not start X11 probe thread".into())
        };

        LinuxHealthReport {
            wayland,
            portal,
            kwin_screenshot2,
            kde_entry,
            window_list: crate::sys::linux::window_list_source(),
            x11,
        }
    }

    fn sanitize_portal_probe(probe: &mut PortalProbe, home: Option<&str>) {
        if let PortalServiceStatus::Failed(msg) = &mut probe.service {
            *msg = shorten_home(msg, home);
        }
        if let PortalInterfaceStatus::Failed(msg) = &mut probe.screenshot {
            *msg = shorten_home(msg, home);
        }
        if let ScreenCastStatus::Failed(msg) = &mut probe.screencast {
            *msg = shorten_home(msg, home);
        }
        if let PortalInterfaceStatus::Failed(msg) = &mut probe.global_shortcuts {
            *msg = shorten_home(msg, home);
        }
    }

    struct RegistryProbe;

    impl Dispatch<WlRegistry, GlobalListContents> for RegistryProbe {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn probe_wayland_globals() -> Result<Vec<WaylandGlobal>, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("could not connect to Wayland display: {e}"))?;
        let (globals, _queue) =
            registry_queue_init::<RegistryProbe>(&conn).map_err(|e| format!("could not read Wayland registry: {e}"))?;
        let mut out: Vec<WaylandGlobal> = globals
            .contents()
            .clone_list()
            .into_iter()
            .map(|g| WaylandGlobal { interface: g.interface, version: g.version })
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    fn probe_portal_dbus(timeout: Duration) -> PortalProbe {
        futures_lite::future::block_on(probe_portal_dbus_async(timeout))
    }

    async fn probe_portal_dbus_async(timeout: Duration) -> PortalProbe {
        let conn = match zbus::connection::Builder::session().method_timeout(timeout).build().await {
            Ok(conn) => conn,
            Err(err) => {
                return PortalProbe {
                    service: PortalServiceStatus::Failed(format!("session bus unavailable: {err}")),
                    ..Default::default()
                };
            }
        };

        let has_owner = match dbus_name_has_owner(&conn, PORTAL_BUS_NAME).await {
            Ok(owned) => owned,
            Err(err) => {
                return PortalProbe {
                    service: PortalServiceStatus::Failed(format!("D-Bus NameHasOwner failed: {err}")),
                    ..Default::default()
                };
            }
        };

        if !has_owner {
            let service = match dbus_is_activatable(&conn, PORTAL_BUS_NAME).await {
                Ok(true) => PortalServiceStatus::NotRunningActivatable,
                Ok(false) => PortalServiceStatus::NotInstalled,
                Err(err) => PortalServiceStatus::Failed(format!("could not list activatable D-Bus services: {err}")),
            };
            return PortalProbe { service, ..Default::default() };
        }

        // The portal service is already running; reading Properties.GetAll starts no services and shows no prompts.
        let screenshot = read_version_interface(&conn, IFACE_SCREENSHOT).await;
        let screencast = read_screencast_interface(&conn).await;
        let global_shortcuts = read_version_interface(&conn, IFACE_GLOBAL_SHORTCUTS).await;

        PortalProbe {
            service: PortalServiceStatus::Running,
            screenshot,
            screencast,
            global_shortcuts,
            config: PortalConfigInfo::default(),
        }
    }

    async fn dbus_name_has_owner(conn: &zbus::Connection, name: &str) -> Result<bool, String> {
        let reply = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &(name,),
            )
            .await
            .map_err(|e| e.to_string())?;
        reply.body().deserialize::<bool>().map_err(|e| e.to_string())
    }

    async fn dbus_is_activatable(conn: &zbus::Connection, name: &str) -> Result<bool, String> {
        let reply = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "ListActivatableNames",
                &(),
            )
            .await
            .map_err(|e| e.to_string())?;
        let names: Vec<String> = reply.body().deserialize().map_err(|e| e.to_string())?;
        Ok(names.iter().any(|n| n == name))
    }

    enum GetAllOutcome {
        Props(HashMap<String, zbus::OwnedVariant>),
        Absent,
        Failed(String),
    }

    async fn portal_get_all(conn: &zbus::Connection, interface: &str) -> GetAllOutcome {
        let reply = conn
            .call_method(
                Some(PORTAL_BUS_NAME),
                PORTAL_OBJECT_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &(interface,),
            )
            .await;
        match reply {
            Ok(msg) => match msg.body().deserialize::<HashMap<String, zbus::OwnedVariant>>() {
                Ok(props) => GetAllOutcome::Props(props),
                Err(e) => GetAllOutcome::Failed(format!("could not read properties: {e}")),
            },
            Err(zbus::Error::MethodError(name, ..))
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.InvalidArgs"
                        | "org.freedesktop.DBus.Error.UnknownInterface"
                        | "org.freedesktop.DBus.Error.UnknownObject"
                ) =>
            {
                GetAllOutcome::Absent
            }
            Err(e) => GetAllOutcome::Failed(e.to_string()),
        }
    }

    fn prop_u32(props: &HashMap<String, zbus::OwnedVariant>, key: &str) -> Option<u32> {
        props.get(key).and_then(|val| u32::try_from(val).ok())
    }

    async fn read_version_interface(conn: &zbus::Connection, interface: &str) -> PortalInterfaceStatus {
        match portal_get_all(conn, interface).await {
            GetAllOutcome::Props(props) => PortalInterfaceStatus::Present { version: prop_u32(&props, "version") },
            GetAllOutcome::Absent => PortalInterfaceStatus::Absent,
            GetAllOutcome::Failed(msg) => PortalInterfaceStatus::Failed(msg),
        }
    }

    async fn read_screencast_interface(conn: &zbus::Connection) -> ScreenCastStatus {
        match portal_get_all(conn, IFACE_SCREENCAST).await {
            GetAllOutcome::Props(props) => ScreenCastStatus::Present(ScreenCastCapabilities {
                version: prop_u32(&props, "version"),
                available_source_types: prop_u32(&props, "AvailableSourceTypes"),
                available_cursor_modes: prop_u32(&props, "AvailableCursorModes"),
            }),
            GetAllOutcome::Absent => ScreenCastStatus::Absent,
            GetAllOutcome::Failed(msg) => ScreenCastStatus::Failed(msg),
        }
    }

    fn probe_kwin_screenshot2(timeout: Duration) -> KwinProbe {
        futures_lite::future::block_on(probe_kwin_screenshot2_async(timeout))
    }

    async fn probe_kwin_screenshot2_async(timeout: Duration) -> KwinProbe {
        let conn = match zbus::connection::Builder::session().method_timeout(timeout).build().await {
            Ok(conn) => conn,
            Err(err) => return KwinProbe::Failed(format!("session bus unavailable: {err}")),
        };
        match dbus_name_has_owner(&conn, KWIN_BUS_NAME).await {
            Ok(false) => return KwinProbe::Absent("org.kde.KWin is not running on the session bus".into()),
            Ok(true) => {}
            Err(err) => return KwinProbe::Failed(format!("could not check org.kde.KWin on session bus: {err}")),
        }

        // Introspect only: never invokes CaptureScreen/CaptureWorkspace and never triggers capture or prompts.
        let reply = conn
            .call_method(
                Some(KWIN_BUS_NAME),
                KWIN_SCREENSHOT2_PATH,
                Some("org.freedesktop.DBus.Introspectable"),
                "Introspect",
                &(),
            )
            .await;
        let xml = match reply {
            Ok(msg) => match msg.body().deserialize::<String>() {
                Ok(xml) => xml,
                Err(e) => return KwinProbe::Failed(format!("could not read KWin introspection XML: {e}")),
            },
            Err(zbus::Error::MethodError(name, ..))
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.UnknownObject" | "org.freedesktop.DBus.Error.UnknownInterface"
                ) =>
            {
                return KwinProbe::Absent("org.kde.KWin does not expose /org/kde/KWin/ScreenShot2".into());
            }
            Err(e) => return KwinProbe::Failed(format!("could not introspect KWin ScreenShot2: {e}")),
        };

        if !introspection_has_interface(&xml, KWIN_SCREENSHOT2_IFACE) {
            return KwinProbe::Absent("org.kde.KWin does not expose org.kde.KWin.ScreenShot2".into());
        }

        let version = conn
            .call_method(
                Some(KWIN_BUS_NAME),
                KWIN_SCREENSHOT2_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(KWIN_SCREENSHOT2_IFACE, "Version"),
            )
            .await
            .ok()
            .and_then(|msg| msg.body().deserialize::<zbus::OwnedVariant>().ok())
            .and_then(|val| u32::try_from(&val).ok());

        KwinProbe::Present { version }
    }

    fn probe_x11() -> Result<bool, String> {
        use x11rb::protocol::xproto::ConnectionExt as _;
        let (conn, _screen) = x11rb::connect(None).map_err(|e| format!("could not connect to X11 display: {e}"))?;
        let reply = conn
            .query_extension(b"MIT-SHM")
            .map_err(|e| format!("could not query X11 MIT-SHM extension: {e}"))?
            .reply()
            .map_err(|e| format!("could not read X11 MIT-SHM reply: {e}"))?;
        Ok(reply.present)
    }

    fn env_paths(var: &str, default: &[&str]) -> Vec<PathBuf> {
        let raw = std::env::var_os(var);
        let paths: Vec<PathBuf> = raw
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|v| std::env::split_paths(v).filter(|p| !p.as_os_str().is_empty()).collect())
            .unwrap_or_default();
        if paths.is_empty() {
            default.iter().map(PathBuf::from).collect()
        } else {
            paths
        }
    }

    fn probe_portal_config(desktop: &str, home: Option<&str>) -> PortalConfigInfo {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.map(|h| PathBuf::from(h).join(".config")));
        let config_dirs = env_paths("XDG_CONFIG_DIRS", &["/etc/xdg"]);
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.map(|h| PathBuf::from(h).join(".local/share")));
        let data_dirs = env_paths("XDG_DATA_DIRS", &["/usr/local/share", "/usr/share"]);

        // Set, it stands for all of the folders.
        let (conf_dirs, portal_dirs) = if let Some(only) = std::env::var_os("XDG_DESKTOP_PORTAL_DIR").filter(|v| !v.is_empty()) {
            (vec![PathBuf::from(&only)], vec![PathBuf::from(only)])
        } else {
            let mut dirs: Vec<PathBuf> = data_home.iter().chain(&data_dirs).map(|d| d.join("xdg-desktop-portal/portals")).collect();
            let fallback = PathBuf::from("/usr/share/xdg-desktop-portal/portals");
            if !dirs.contains(&fallback) {
                dirs.push(fallback);
            }
            (portals_conf_dirs(config_home.as_deref(), &config_dirs, data_home.as_deref(), &data_dirs), dirs)
        };
        let names = portals_conf_names(desktop);
        let read_conf = |path: PathBuf| {
            let conf = parse_portals_conf(&std::fs::read_to_string(&path).ok()?);
            // Without anything preferred it doesn't count.
            (conf != ParsedPortalsConf::default()).then(|| (shorten_home(&path.to_string_lossy(), home), conf))
        };
        let confs: Vec<(String, ParsedPortalsConf)> = conf_dirs.iter().filter_map(|dir| names.iter().find_map(|name| read_conf(dir.join(name)))).collect();

        let mut installed_by_name: BTreeMap<String, PortalFileEntry> = BTreeMap::new();
        for dir in portal_dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension() != Some(OsStr::new("portal")) {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
                if installed_by_name.contains_key(stem) {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    installed_by_name.insert(stem.to_string(), parse_portal_file(stem, &text));
                }
            }
        }
        let installed: Vec<PortalFileEntry> = installed_by_name.into_values().collect();

        resolve_portal_config(&confs, desktop, &installed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_home_replaces_that_folder_only() {
        assert_eq!(shorten_home("/home/alice/.config/xdg-desktop-portal/portals.conf", Some("/home/alice")), "~/.config/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/home/alice/.config/xdg-desktop-portal/portals.conf", Some("/home/alice/")), "~/.config/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/home/alice", Some("/home/alice")), "~");
        assert_eq!(shorten_home("/home/alice2/file", Some("/home/alice")), "/home/alice2/file");
        assert_eq!(shorten_home("/usr/share/xdg-desktop-portal/portals.conf", Some("/home/alice")), "/usr/share/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/usr/share/file", Some("/")), "/usr/share/file");
        assert_eq!(shorten_home("/home/alice/file", None), "/home/alice/file");
        assert_eq!(shorten_home("/mnt/home/alice/file", Some("/home/alice")), "/mnt/home/alice/file");
        assert_eq!(
            shorten_home("cannot open '/home/alice/a' (unix:path=/home/alice/b), file:///home/alice, not /home/alice2/c", Some("/home/alice")),
            "cannot open '~/a' (unix:path=~/b), file://~, not /home/alice2/c"
        );
    }

    #[test]
    fn screencast_bitmasks_and_persistence_decode_per_spec() {
        assert_eq!(decode_source_types(0), Vec::<&str>::new());
        assert_eq!(decode_source_types(1), vec!["monitor"]);
        assert_eq!(decode_source_types(3), vec!["monitor", "window"]);
        assert_eq!(decode_source_types(7), vec!["monitor", "window", "virtual"]);

        assert_eq!(decode_cursor_modes(0), Vec::<&str>::new());
        assert_eq!(decode_cursor_modes(3), vec!["hidden", "embedded"]);
        assert_eq!(decode_cursor_modes(7), vec!["hidden", "embedded", "metadata"]);

        assert!(!screencast_supports_persistence(3));
        assert!(screencast_supports_persistence(4));
        assert!(screencast_supports_persistence(6));
    }

    fn resolved(backend: &str, by: BackendChoice) -> PortalBackendResolution {
        PortalBackendResolution::Resolved { backend: backend.into(), by }
    }

    #[test]
    fn portals_conf_and_portal_files_resolve_backends() {
        let conf_text = "\
# user override
[preferred]
default=hyprland;gtk
org.freedesktop.impl.portal.FileChooser=folio;gtk
org.freedesktop.impl.portal.GlobalShortcuts=none
";
        let conf = parse_portals_conf(conf_text);
        assert_eq!(conf.default, vec!["hyprland", "gtk"]);
        assert_eq!(conf.interfaces.get("org.freedesktop.impl.portal.GlobalShortcuts"), Some(&vec!["none".to_string()]));

        let hypr = parse_portal_file(
            "hyprland",
            "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.hyprland\nInterfaces=org.freedesktop.impl.portal.Screenshot;org.freedesktop.impl.portal.ScreenCast;org.freedesktop.impl.portal.GlobalShortcuts;\nUseIn=Hyprland;sway;\n",
        );
        let gtk = parse_portal_file(
            "gtk",
            "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.gtk\nInterfaces=org.freedesktop.impl.portal.FileChooser;\nUseIn=gnome\n",
        );

        let info = resolve_portal_config(&[("~/.config/xdg-desktop-portal/hyprland-portals.conf".into(), conf)], "Hyprland", &[gtk, hypr]);
        assert_eq!(info.config_files[0].default_backends, vec!["hyprland", "gtk"]);
        assert_eq!(info.installed_backends, vec!["gtk", "hyprland"]);
        assert_eq!(info.screenshot_backend, resolved("hyprland", BackendChoice::Configured));
        assert_eq!(info.screencast_backend, resolved("hyprland", BackendChoice::Configured));
        assert_eq!(info.global_shortcuts_backend, PortalBackendResolution::Disabled);
    }

    #[test]
    fn portals_conf_handles_wildcard_missing_and_legacy_use_in() {
        let kde = parse_portal_file(
            "kde",
            "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.kde\nInterfaces=org.freedesktop.impl.portal.Screenshot;org.freedesktop.impl.portal.ScreenCast;\nUseIn=kde\n",
        );

        // Missing configured backend reports ConfiguredMissing.
        let conf = parse_portals_conf("[preferred]\ndefault=wlr;gtk\n");
        let missing = resolve_portal_config(&[("/etc/xdg-desktop-portal/sway-portals.conf".into(), conf)], "sway", std::slice::from_ref(&kde));
        assert_eq!(
            missing.screenshot_backend,
            PortalBackendResolution::ConfiguredMissing { configured: vec!["wlr".into(), "gtk".into()] }
        );

        // Wildcard `*` picks installed backend.
        let star = parse_portals_conf("[preferred]\ndefault=*\n");
        let wildcard = resolve_portal_config(&[("/etc/xdg-desktop-portal/portals.conf".into(), star)], "KDE", std::slice::from_ref(&kde));
        assert_eq!(wildcard.screencast_backend, resolved("kde", BackendChoice::Configured));

        // No portals.conf falls back to UseIn=.
        let legacy = resolve_portal_config(&[], "KDE", std::slice::from_ref(&kde));
        assert_eq!(legacy.screenshot_backend, resolved("kde", BackendChoice::UseIn));
        assert_eq!(legacy.global_shortcuts_backend, PortalBackendResolution::Unresolved);
    }

    #[test]
    fn a_portals_conf_that_finds_nothing_leaves_it_to_what_comes_after_it() {
        let backend = |name: &str, interfaces: &[&str], use_in: &str| PortalFileEntry {
            name: name.into(),
            dbus_name: Some(format!("org.freedesktop.impl.portal.desktop.{name}")),
            interfaces: interfaces.iter().map(|i| format!("org.freedesktop.impl.portal.{i}")).collect(),
            use_in: vec![use_in.into()],
        };
        let installed = [backend("gtk", &["Screenshot", "GlobalShortcuts"], "gnome"), backend("hyprland", &["Screenshot", "ScreenCast"], "Hyprland"), backend("alpha", &["Screenshot"], "other")];
        let find = |confs: &[&str], desktop: &str| {
            let confs: Vec<_> = confs.iter().enumerate().map(|(n, c)| (n.to_string(), parse_portals_conf(c))).collect();
            let info = resolve_portal_config(&confs, desktop, &installed);
            (info.screenshot_backend, info.screencast_backend, info.global_shortcuts_backend)
        };
        let own = "[preferred]\norg.freedesktop.impl.portal.Screenshot=wlr\n";
        let last = resolved("gtk", BackendChoice::LastResort);
        // The interface's own list, then the default, then the next file, then `UseIn=`, then the GTK backend.
        let one = find(&["[preferred]\ndefault=hyprland\norg.freedesktop.impl.portal.Screenshot=wlr\n"], "sway");
        assert_eq!(one, (resolved("hyprland", BackendChoice::Configured), resolved("hyprland", BackendChoice::Configured), last.clone()));
        assert_eq!(find(&[own, "[preferred]\ndefault=gtk\n"], "sway").0, resolved("gtk", BackendChoice::Configured));
        assert_eq!(find(&[own], "Hyprland"), (resolved("hyprland", BackendChoice::UseIn), resolved("hyprland", BackendChoice::UseIn), last.clone()));
        assert_eq!(find(&[own], "sway"), (last, PortalBackendResolution::Unresolved, resolved("gtk", BackendChoice::LastResort)));
        // Any backend is the desktop's own first.
        assert_eq!(find(&["[preferred]\ndefault=*\n"], "Hyprland").0, resolved("hyprland", BackendChoice::Configured));
        assert_eq!(find(&["[preferred]\ndefault=gtk;none\n"], "Hyprland").0, PortalBackendResolution::Disabled);
    }

    #[test]
    fn portals_conf_files_follow_spec_precedence() {
        assert_eq!(portals_conf_names("Budgie:GNOME"), ["budgie-portals.conf", "gnome-portals.conf", "portals.conf"]);
        let dirs = portals_conf_dirs(
            Some(Path::new("/home/u/.config")),
            &[PathBuf::from("/etc/xdg")],
            Some(Path::new("/home/u/.local/share")),
            &[PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")],
        );
        assert_eq!(
            dirs,
            ["/home/u/.config", "/etc/xdg", "/etc", "/home/u/.local/share", "/usr/local/share", "/usr/share"].map(|d| Path::new(d).join("xdg-desktop-portal"))
        );
    }

    #[test]
    fn introspection_matches_kwin_interface() {
        let xml = r#"<node><interface name="org.kde.KWin.ScreenShot2"><property name="Version" type="u" access="read"/></interface></node>"#;
        assert!(introspection_has_interface(xml, "org.kde.KWin.ScreenShot2"));
        assert!(!introspection_has_interface(xml, "org.kde.KWin.Other"));
    }

    #[test]
    fn timed_probe_returns_ready_and_times_out_when_stalled() {
        let rx = spawn_timed("diag-test-fast", || 42u32).unwrap();
        assert!(matches!(recv_until(rx, Instant::now() + Duration::from_secs(1)), TimedRecv::Ready(42)));

        let stalled = spawn_timed("diag-test-slow", || {
            std::thread::sleep(Duration::from_millis(200));
            99u32
        })
        .unwrap();
        assert!(matches!(recv_until(stalled, Instant::now() + Duration::from_millis(20)), TimedRecv::TimedOut));
    }
}
