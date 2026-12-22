use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Everything [`crate::SessionProfile`] reads from the system, captured once. Fixtures store this as JSON, so a
/// profile recorded on a real desktop can be replayed in a test. Paths and ids are not kept (see `PRESENCE_ONLY`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    /// Environment variables that matter, by name. Only the names in [`Environment::VARIABLES`] are kept.
    pub variables: BTreeMap<String, String>,
    /// `/etc/os-release`.
    pub os_release: String,
    /// `/.flatpak-info` exists.
    pub flatpak_info: bool,
    /// Wayland globals offered by the compositor, as `interface` names (`zwlr_layer_shell_v1`). `None` until probed.
    pub wayland_globals: Option<Vec<String>>,
}

impl Environment {
    /// The variables the profile looks at. Anything else is not copied, so a profile file holds no personal data.
    pub const VARIABLES: &'static [&'static str] = &[
        "XDG_SESSION_TYPE",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "SWAYSOCK",
        "NIRI_SOCKET",
        "I3SOCK",
        "KDE_FULL_SESSION",
        "FLATPAK_ID",
        "SNAP",
        "APPIMAGE",
    ];

    /// Variables whose value is a path or an id that can identify the user. The profile only needs to know they are
    /// set, so `from_process` stores `"set"` for them and the exported file is safe to commit.
    const PRESENCE_ONLY: &'static [&'static str] =
        &["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET", "I3SOCK", "FLATPAK_ID", "SNAP", "APPIMAGE"];

    /// Reads the running system. Wayland globals are not probed here: that needs a connection to the compositor,
    /// which belongs to the platform crates.
    pub fn from_process() -> Self {
        let mut env = Environment::default();
        for name in Self::VARIABLES {
            if let Ok(value) = std::env::var(name).map(|v| if Self::PRESENCE_ONLY.contains(name) { "set".to_string() } else { v }) {
                if !value.is_empty() {
                    env.variables.insert((*name).to_string(), value);
                }
            }
        }
        // A native ShareX started by another AppImage inherits its `$APPIMAGE` (#1285).
        let exe = std::env::current_exe();
        if !exe.as_deref().is_ok_and(|exe| own_appimage(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), exe).is_some()) {
            env.variables.remove("APPIMAGE");
        }
        #[cfg(target_os = "linux")]
        {
            let text = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
            // Only the fields the profile reads, so an exported file carries no URLs or build ids.
            env.os_release = text.lines().filter(|l| ["ID=", "VERSION_ID=", "ID_LIKE="].iter().any(|k| l.starts_with(k))).collect::<Vec<_>>().join("\n");
            env.flatpak_info = std::path::Path::new("/.flatpak-info").exists();
        }
        env
    }

    pub(crate) fn var(&self, name: &str) -> Option<&str> {
        self.variables.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
}

/// The AppImage file `exe` runs from: `appimage` (`$APPIMAGE`), only when `exe` lies in that AppImage's mount
/// (`appdir`, `$APPDIR`) and the file is there. Child processes inherit both variables, so another AppImage that
/// started ShareX leaves its own behind: a startup or file manager entry written from them would start that program,
/// and the session would be taken for an AppImage sandbox (#1285). Anything unset, relative or unreadable means no
/// AppImage.
pub fn own_appimage(appimage: Option<OsString>, appdir: Option<OsString>, exe: &Path) -> Option<PathBuf> {
    let appimage = PathBuf::from(appimage?);
    let appdir = PathBuf::from(appdir?);
    if !appimage.is_absolute() || !appdir.is_absolute() {
        return None;
    }
    let appdir = appdir.canonicalize().ok()?;
    // The root holds every file, so it says nothing about where `exe` runs from.
    appdir.parent()?;
    let inside = exe.canonicalize().ok()?.starts_with(&appdir);
    (inside && appimage.metadata().ok()?.is_file()).then_some(appimage)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mounted AppImage (`mount/usr/bin/sharex`), its file and another program's AppImage and mount.
    #[test]
    fn only_the_appimage_sharex_runs_from_counts() {
        let root = sharex_test_support::temp_path("session appimage");
        let mount = root.join(".mount_ShareX");
        let other_mount = root.join(".mount_Other");
        std::fs::create_dir_all(mount.join("usr/bin")).unwrap();
        std::fs::create_dir_all(&other_mount).unwrap();
        let exe = mount.join("usr/bin/sharex");
        let native = root.join("sharex");
        let ours = root.join("ShareX.AppImage");
        let other = root.join("Other.AppImage");
        for file in [&exe, &native, &ours, &other] {
            std::fs::write(file, "").unwrap();
        }
        let own = |appimage: &Path, appdir: &Path, exe: &Path| own_appimage(Some(appimage.into()), Some(appdir.into()), exe);

        assert_eq!(own(&ours, &mount, &exe), Some(ours.clone()));
        // A native ShareX started by another AppImage: both variables inherited, the executable outside the mount.
        assert_eq!(own(&other, &other_mount, &native), None);
        assert_eq!(own(&ours, &mount, &native), None);
        // Unset or empty.
        assert_eq!(own_appimage(None, Some(mount.clone().into()), &exe), None);
        assert_eq!(own_appimage(Some(ours.clone().into()), None, &exe), None);
        assert_eq!(own(Path::new(""), &mount, &exe), None);
        // The root holds everything.
        assert_eq!(own(&ours, Path::new("/"), &native), None);
    }
}
