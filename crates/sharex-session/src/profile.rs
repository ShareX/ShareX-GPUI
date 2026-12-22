use crate::Environment;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
    Other,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }
}

/// The session the user is logged in to, never the display ShareX happens to connect through: a Wayland session is
/// Wayland even when ShareX itself runs under XWayland (R002 P3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionType {
    Wayland,
    X11,
    /// Windows or macOS.
    Native,
    /// A Linux session with no display variables, or another system.
    Unknown,
}

/// The compositor or window manager. Used for compositor-private interfaces and known problems only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compositor {
    Gnome,
    Kde,
    Sway,
    Hyprland,
    River,
    Labwc,
    Wayfire,
    Niri,
    Cosmic,
    Xfce,
    Cinnamon,
    Mate,
    Lxqt,
    I3,
    /// A desktop we have no name for, as the session reports it. It still works through standard protocols.
    Other(String),
    Unknown,
}

impl Compositor {
    /// Matches one `XDG_CURRENT_DESKTOP` entry. Comparison is case-insensitive and ignores a `X-` prefix.
    fn from_desktop_entry(entry: &str) -> Option<Self> {
        let e = entry.trim().to_ascii_lowercase();
        let e = e.strip_prefix("x-").unwrap_or(&e);
        Some(match e {
            "gnome" | "gnome-classic" | "ubuntu" => Compositor::Gnome,
            "kde" | "plasma" => Compositor::Kde,
            "sway" => Compositor::Sway,
            "hyprland" => Compositor::Hyprland,
            "river" => Compositor::River,
            "labwc" => Compositor::Labwc,
            "wayfire" => Compositor::Wayfire,
            "niri" => Compositor::Niri,
            "cosmic" => Compositor::Cosmic,
            "xfce" => Compositor::Xfce,
            "cinnamon" => Compositor::Cinnamon,
            "mate" => Compositor::Mate,
            "lxqt" => Compositor::Lxqt,
            "i3" => Compositor::I3,
            _ => return None,
        })
    }

    pub fn name(&self) -> &str {
        match self {
            Compositor::Gnome => "GNOME",
            Compositor::Kde => "KDE Plasma",
            Compositor::Sway => "Sway",
            Compositor::Hyprland => "Hyprland",
            Compositor::River => "river",
            Compositor::Labwc => "labwc",
            Compositor::Wayfire => "Wayfire",
            Compositor::Niri => "niri",
            Compositor::Cosmic => "COSMIC",
            Compositor::Xfce => "Xfce",
            Compositor::Cinnamon => "Cinnamon",
            Compositor::Mate => "MATE",
            Compositor::Lxqt => "LXQt",
            Compositor::I3 => "i3",
            Compositor::Other(name) => name,
            Compositor::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sandbox {
    Native,
    Flatpak,
    Snap,
    AppImage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Distro {
    pub id: String,
    pub version_id: String,
    pub id_like: Vec<String>,
}

impl Distro {
    fn parse(os_release: &str) -> Self {
        let mut d = Distro::default();
        for line in os_release.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim().trim_matches(['"', '\'']);
            match key.trim() {
                "ID" => d.id = value.to_string(),
                "VERSION_ID" => d.version_id = value.to_string(),
                "ID_LIKE" => d.id_like = value.split_whitespace().map(str::to_string).collect(),
                _ => {}
            }
        }
        d
    }
}

/// One record of what system this is. Every platform crate reads it instead of probing for itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProfile {
    pub os: Os,
    pub session_type: SessionType,
    pub compositor: Compositor,
    /// `XDG_CURRENT_DESKTOP` as the session reports it, for `--diagnose` and bug reports.
    pub desktop: String,
    pub sandbox: Sandbox,
    pub distro: Distro,
    /// Wayland globals, when probed. `None` means unknown, which is not the same as "none offered".
    pub wayland_globals: Option<Vec<String>>,
}

impl SessionProfile {
    /// Probes the running system. Windows and macOS have no session variables to read.
    pub fn detect() -> Self {
        Self::from_environment(Os::current(), &Environment::from_process())
    }

    /// The pure half of [`SessionProfile::detect`], run against a recorded environment in tests.
    pub fn from_environment(os: Os, env: &Environment) -> Self {
        let session_type = match os {
            Os::Linux => linux_session_type(env),
            Os::Windows | Os::MacOs => SessionType::Native,
            Os::Other => SessionType::Unknown,
        };
        let desktop = env.var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_string();
        let compositor = if os == Os::Linux { linux_compositor(env, &desktop) } else { Compositor::Unknown };
        let sandbox = if env.flatpak_info || env.var("FLATPAK_ID").is_some() {
            Sandbox::Flatpak
        } else if env.var("SNAP").is_some() {
            Sandbox::Snap
        } else if env.var("APPIMAGE").is_some() {
            Sandbox::AppImage
        } else {
            Sandbox::Native
        };
        SessionProfile {
            os,
            session_type,
            compositor,
            desktop,
            sandbox,
            distro: Distro::parse(&env.os_release),
            wayland_globals: env.wayland_globals.clone(),
        }
    }

    /// True when the compositor offered this Wayland global, or when globals are unknown (then every rung stays in
    /// the plan and the platform crate verifies it).
    pub fn offers_global(&self, interface: &str) -> bool {
        match &self.wayland_globals {
            Some(globals) => globals.iter().any(|g| g == interface),
            None => true,
        }
    }
}

fn linux_session_type(env: &Environment) -> SessionType {
    match env.var("XDG_SESSION_TYPE").map(str::to_ascii_lowercase).as_deref() {
        Some("wayland") => return SessionType::Wayland,
        Some("x11") => return SessionType::X11,
        _ => {}
    }
    // No usable session type from the login manager (a compositor started from a tty reports `tty`). A Wayland
    // compositor's own variables prove a Wayland session even when ShareX runs under XWayland and has no
    // WAYLAND_DISPLAY (R002 P3: XWayland is never X11). Then the display variables; Wayland wins, because a Wayland
    // session also sets DISPLAY.
    if ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET"].iter().any(|v| env.var(v).is_some()) || env.var("WAYLAND_DISPLAY").is_some() {
        SessionType::Wayland
    } else if env.var("DISPLAY").is_some() {
        SessionType::X11
    } else {
        SessionType::Unknown
    }
}

fn linux_compositor(env: &Environment, desktop: &str) -> Compositor {
    // Compositor-specific variables are stronger evidence than a desktop name that a distribution may rewrite.
    if env.var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return Compositor::Hyprland;
    }
    if env.var("NIRI_SOCKET").is_some() {
        return Compositor::Niri;
    }
    if env.var("SWAYSOCK").is_some() {
        return Compositor::Sway;
    }
    for entry in desktop.split(':') {
        if let Some(c) = Compositor::from_desktop_entry(entry) {
            return c;
        }
    }
    for name in ["XDG_SESSION_DESKTOP", "DESKTOP_SESSION"] {
        if let Some(c) = env.var(name).and_then(Compositor::from_desktop_entry) {
            return c;
        }
    }
    if env.var("KDE_FULL_SESSION").is_some() {
        return Compositor::Kde;
    }
    if env.var("I3SOCK").is_some() {
        return Compositor::I3;
    }
    match desktop.split(':').next().filter(|d| !d.is_empty()) {
        Some(other) => Compositor::Other(other.to_string()),
        None => Compositor::Unknown,
    }
}
