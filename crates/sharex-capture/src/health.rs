//! Non-interactive Linux desktop health checks for `sharex --diagnose`.
//!
//! Every check in this module is strictly read-only: it reads properties, introspects D-Bus objects,
//! lists Wayland registry globals, queries X11 extensions, and reads portal configuration files on disk.
//! It never opens a portal session, never triggers a permission prompt, never captures a frame, never
//! starts a recording, and never writes to disk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

    /// Highest offered version of `interface`, if probed and present.
    pub fn version_of(&self, interface: &str) -> Option<u32> {
        match self {
            WaylandProbe::Probed(globals) => {
                globals.iter().filter(|g| g.interface == interface).map(|g| g.version).max()
            }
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
    TimedOut,
    Failed(String),
}

/// Version and read-only capability properties of `org.freedesktop.portal.ScreenCast`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScreenCastStatus {
    #[default]
    NotChecked,
    Present(ScreenCastCapabilities),
    Absent,
    TimedOut,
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
    /// Path to the active `portals.conf` (with `$HOME` shortened to `~`), if one matched.
    pub config_path: Option<String>,
    /// `default=...` entry from `[preferred]`, if present.
    pub default_backends: Vec<String>,
    /// Installed `.portal` backend names (file stems, sorted).
    pub installed_backends: Vec<String>,
    /// Resolved backend for `org.freedesktop.impl.portal.Screenshot`.
    pub screenshot_backend: PortalBackendResolution,
    /// Resolved backend for `org.freedesktop.impl.portal.ScreenCast`.
    pub screencast_backend: PortalBackendResolution,
    /// Resolved backend for `org.freedesktop.impl.portal.GlobalShortcuts`.
    pub global_shortcuts_backend: PortalBackendResolution,
}

/// Which `.portal` backend handles a given portal interface according to `portals.conf` / `.portal` files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalBackendResolution {
    #[default]
    Unresolved,
    /// Explicitly disabled via `none` in `portals.conf`.
    Disabled,
    /// Matched an installed `.portal` file by name (e.g. `hyprland`, `kde`, `gnome`, `wlr`).
    Resolved { backend: String, via_legacy_use_in: bool },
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

/// Replaces a leading `$HOME` directory with `~` so user names are never printed in diagnostics.
pub fn shorten_home(path: &str, home: Option<&str>) -> String {
    let Some(home) = home else {
        return path.to_string();
    };
    let trimmed = home.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path.to_string();
    }
    if path == trimmed {
        return "~".to_string();
    }
    if let Some(rest) = path.strip_prefix(trimmed)
        && (rest.starts_with('/') || rest.starts_with('\\'))
    {
        return format!("~{rest}");
    }
    path.to_string()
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

/// Candidate `portals.conf` paths in the exact precedence order defined by `portals.conf(5)`.
pub fn portals_conf_candidates(
    desktop: &str,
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

    let desktop_names: Vec<String> = desktop
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let mut out = Vec::new();
    for dir in dirs {
        for name in &desktop_names {
            out.push(dir.join(format!("{name}-portals.conf")));
        }
        out.push(dir.join("portals.conf"));
    }
    out
}

/// Resolves portal backend configuration from an optional matched `portals.conf` and installed `.portal` entries.
pub fn resolve_portal_config(
    config_path: Option<String>,
    conf: Option<&ParsedPortalsConf>,
    desktop: &str,
    installed: &[PortalFileEntry],
) -> PortalConfigInfo {
    let mut sorted_installed: Vec<&PortalFileEntry> = installed.iter().collect();
    sorted_installed.sort_by(|a, b| a.name.cmp(&b.name));

    let installed_backends = sorted_installed.iter().map(|p| p.name.clone()).collect();
    let default_backends = conf.map(|c| c.default.clone()).unwrap_or_default();

    let desktop_entries: Vec<String> = desktop
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let resolve_iface = |impl_iface: &str| -> PortalBackendResolution {
        if let Some(conf) = conf {
            let prefs = conf.interfaces.get(impl_iface).unwrap_or(&conf.default);
            if prefs.is_empty() {
                return PortalBackendResolution::Unresolved;
            }
            for pref in prefs {
                if pref.eq_ignore_ascii_case("none") {
                    return PortalBackendResolution::Disabled;
                }
                if pref == "*" {
                    if let Some(found) = sorted_installed.iter().find(|p| p.interfaces.iter().any(|i| i == impl_iface)) {
                        return PortalBackendResolution::Resolved {
                            backend: found.name.clone(),
                            via_legacy_use_in: false,
                        };
                    }
                    continue;
                }
                if let Some(found) = sorted_installed
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(pref) && p.interfaces.iter().any(|i| i == impl_iface))
                {
                    return PortalBackendResolution::Resolved {
                        backend: found.name.clone(),
                        via_legacy_use_in: false,
                    };
                }
            }
            return PortalBackendResolution::ConfiguredMissing { configured: prefs.clone() };
        }

        // Legacy fallback when no portals.conf exists: match installed `.portal` files by `UseIn=`.
        for entry in &desktop_entries {
            if let Some(found) = sorted_installed.iter().find(|p| {
                p.interfaces.iter().any(|i| i == impl_iface)
                    && p.use_in.iter().any(|u| u.eq_ignore_ascii_case(entry))
            }) {
                return PortalBackendResolution::Resolved {
                    backend: found.name.clone(),
                    via_legacy_use_in: true,
                };
            }
        }
        PortalBackendResolution::Unresolved
    };

    PortalConfigInfo {
        config_path,
        default_backends,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_home_replaces_exact_prefix_only() {
        assert_eq!(shorten_home("/home/alice/.config/xdg-desktop-portal/portals.conf", Some("/home/alice")), "~/.config/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/home/alice/.config/xdg-desktop-portal/portals.conf", Some("/home/alice/")), "~/.config/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/home/alice", Some("/home/alice")), "~");
        assert_eq!(shorten_home("/home/alice2/file", Some("/home/alice")), "/home/alice2/file");
        assert_eq!(shorten_home("/usr/share/xdg-desktop-portal/portals.conf", Some("/home/alice")), "/usr/share/xdg-desktop-portal/portals.conf");
        assert_eq!(shorten_home("/usr/share/file", Some("/")), "/usr/share/file");
        assert_eq!(shorten_home("/home/alice/file", None), "/home/alice/file");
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

        let info = resolve_portal_config(Some("~/.config/xdg-desktop-portal/hyprland-portals.conf".into()), Some(&conf), "Hyprland", &[gtk, hypr]);
        assert_eq!(info.installed_backends, vec!["gtk", "hyprland"]);
        assert_eq!(
            info.screenshot_backend,
            PortalBackendResolution::Resolved { backend: "hyprland".into(), via_legacy_use_in: false }
        );
        assert_eq!(
            info.screencast_backend,
            PortalBackendResolution::Resolved { backend: "hyprland".into(), via_legacy_use_in: false }
        );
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
        let missing = resolve_portal_config(Some("/etc/xdg-desktop-portal/sway-portals.conf".into()), Some(&conf), "sway", std::slice::from_ref(&kde));
        assert_eq!(
            missing.screenshot_backend,
            PortalBackendResolution::ConfiguredMissing { configured: vec!["wlr".into(), "gtk".into()] }
        );

        // Wildcard `*` picks installed backend.
        let star = parse_portals_conf("[preferred]\ndefault=*\n");
        let wildcard = resolve_portal_config(Some("/etc/xdg-desktop-portal/portals.conf".into()), Some(&star), "KDE", std::slice::from_ref(&kde));
        assert_eq!(
            wildcard.screencast_backend,
            PortalBackendResolution::Resolved { backend: "kde".into(), via_legacy_use_in: false }
        );

        // No portals.conf falls back to UseIn=.
        let legacy = resolve_portal_config(None, None, "KDE", std::slice::from_ref(&kde));
        assert_eq!(
            legacy.screenshot_backend,
            PortalBackendResolution::Resolved { backend: "kde".into(), via_legacy_use_in: true }
        );
        assert_eq!(legacy.global_shortcuts_backend, PortalBackendResolution::Unresolved);
    }

    #[test]
    fn portals_conf_candidates_follow_spec_precedence() {
        let candidates = portals_conf_candidates(
            "Budgie:GNOME",
            Some(Path::new("/home/u/.config")),
            &[PathBuf::from("/etc/xdg")],
            Some(Path::new("/home/u/.local/share")),
            &[PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")],
        );
        assert_eq!(
            &candidates[..4],
            &[
                PathBuf::from("/home/u/.config/xdg-desktop-portal/budgie-portals.conf"),
                PathBuf::from("/home/u/.config/xdg-desktop-portal/gnome-portals.conf"),
                PathBuf::from("/home/u/.config/xdg-desktop-portal/portals.conf"),
                PathBuf::from("/etc/xdg/xdg-desktop-portal/budgie-portals.conf"),
            ]
        );
    }

    #[test]
    fn introspection_matches_kwin_interface() {
        let xml = r#"<node><interface name="org.kde.KWin.ScreenShot2"><property name="Version" type="u" access="read"/></interface></node>"#;
        assert!(introspection_has_interface(xml, "org.kde.KWin.ScreenShot2"));
        assert!(!introspection_has_interface(xml, "org.kde.KWin.Other"));
    }
}
