//! Start ShareX when the user logs in (`StartupManager`): reads and changes the system's startup entry for this
//! executable. Each entry starts ShareX with `-silent`, so it starts in the tray (`StartupOptions.SilentRun`).
//!
//! | System | Entry | Turned off outside ShareX |
//! |---|---|---|
//! | Windows | `ShareX.lnk` in the Startup folder ([`windows`]) | Task Manager, in `StartupApproved` |
//! | Linux X11 and Wayland, BSD | `ShareX.desktop` in `~/.config/autostart` ([`xdg`]) | `Hidden=true`, `X-GNOME-Autostart-enabled=false` |
//! | macOS | `com.getsharex.ShareX.plist` in `~/Library/LaunchAgents` ([`launchd`]) | not detected |
//!
//! The C# app is built for Windows only, so the Linux and macOS entries are this app's own. The
//! Microsoft Store and Steam builds of the C# app (a `StartupTask`, the Steam launcher as the target) have no Rust
//! build yet. Inside a Flatpak or Snap sandbox the autostart folder is the sandbox's own, which the desktop never
//! reads, so the option is not available there until the background portal is used.

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod launchd;
#[cfg(windows)]
pub mod windows;
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub mod xdg;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The argument every startup entry passes (`ShortcutHelpers.SetShortcut(..., "-silent")`).
pub const SILENT_ARGUMENT: &str = "-silent";

/// `StartupState`: what the startup entry is. The policy states come from the Microsoft Store's `StartupTask`, which
/// no Rust build has yet, so nothing reports them today; the option shows them as the C# app does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupState {
    Disabled,
    DisabledByUser,
    Enabled,
    #[allow(dead_code)]
    DisabledByPolicy,
    #[allow(dead_code)]
    EnabledByPolicy,
}

/// The executable a startup entry starts (`StartupManager.StartupTargetPath`), and how entries are compared with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupTarget {
    pub path: PathBuf,
    /// Windows compares paths ignoring case (`StringComparison.OrdinalIgnoreCase`).
    pub case_insensitive: bool,
}

impl StartupTarget {
    /// Whether an entry that starts `program` starts this executable.
    pub fn matches(&self, program: &Path) -> bool {
        if self.case_insensitive {
            program.to_string_lossy().to_lowercase() == self.path.to_string_lossy().to_lowercase()
        } else {
            program == self.path
        }
    }

    /// This executable (`Environment.ProcessPath`). An AppImage runs from a mount that changes on every start, so
    /// there the entry starts the AppImage file itself ([`own_launch_path`]).
    pub fn current() -> std::io::Result<Self> {
        let (appimage, appdir) = appimage_variables();
        let current = std::env::current_exe();
        // An AppImage is the program itself: the file it was started from is the path that does not change. The
        // launcher is not used there: under the mount of an AppImage it is a path that is gone when the program
        // exits, and an entry that points at it is broken at the next start.
        let own = match &current {
            Ok(exe) => own_appimage(appimage, appdir, exe),
            Err(_) => None,
        };
        let path = match own {
            Some(appimage) => appimage,
            // Not an AppImage: the launcher is the stable path, and the entry starts it and not the copy of
            // the program in a slot.
            None => match sharex_core::paths::launcher_path() {
                Some(launcher) => launcher,
                None => sharex_core::sys::original_executable(current?),
            },
        };
        Ok(StartupTarget { path, case_insensitive: cfg!(windows) })
    }
}

/// `$APPIMAGE` and `$APPDIR`, where AppImages exist (Linux and BSD).
pub fn appimage_variables() -> (Option<OsString>, Option<OsString>) {
    if cfg!(all(unix, not(target_os = "macos"))) {
        (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"))
    } else {
        (None, None)
    }
}

pub use sharex_session::own_appimage;

/// The program that the file manager entries start: this copy's AppImage file ([`own_appimage`]), else the
/// running executable `current`.
#[cfg_attr(windows, allow(dead_code))] // `integration::file_manager` is not built on Windows.
pub fn own_launch_path(appimage: Option<OsString>, appdir: Option<OsString>, current: std::io::Result<PathBuf>) -> std::io::Result<PathBuf> {
    let exe = current?;
    Ok(own_appimage(appimage, appdir, &exe).unwrap_or(exe))
}

/// Inside a Flatpak or Snap sandbox, where the autostart folder ShareX sees is not the desktop's.
#[cfg(all(unix, not(target_os = "macos")))]
fn sandboxed() -> bool {
    Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some_and(|s| !s.is_empty())
}

/// `StartupManager.State` (get). An error means the state cannot be read; the option is then disabled.
pub fn state() -> Result<StartupState, String> {
    let target = StartupTarget::current().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        windows::state(&target).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let folder = launchd::folder().ok_or(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_HomeFolderNotFound))?;
        Ok(launchd::state_in(&folder, &target))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if sandboxed() {
            return Err(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_StartupSandbox).into());
        }
        let folder = xdg::folder().ok_or(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_DataFolderNotFound))?;
        Ok(xdg::state_in(&folder, &target))
    }
}

/// Brings a startup entry that an earlier version wrote up to date.
pub fn refresh() {
    #[cfg(target_os = "macos")]
    {
        let (Some(folder), Ok(target)) = (launchd::folder(), StartupTarget::current()) else { return };
        match launchd::refresh_in(&folder, &target) {
            Ok(true) => log::info!("the launch agent of an earlier version was brought up to date"),
            Ok(false) => {}
            Err(e) => log::warn!("cannot bring the launch agent up to date: {e}"),
        }
    }
}

/// `StartupManager.State = Enabled or Disabled` (set).
pub fn set(enable: bool) -> Result<(), String> {
    let target = StartupTarget::current().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        windows::set(&target, enable).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let folder = launchd::folder().ok_or(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_HomeFolderNotFound))?;
        launchd::set_in(&folder, &target, enable).map_err(|e| e.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if sandboxed() {
            return Err(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_StartupSandbox).into());
        }
        let folder = xdg::folder().ok_or(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_DataFolderNotFound))?;
        xdg::set_in(&folder, &target, enable).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_compare_ignoring_case_only_on_windows() {
        let windows = StartupTarget { path: PathBuf::from(r"C:\Program Files\ShareX\ShareX.exe"), case_insensitive: true };
        assert!(windows.matches(Path::new(r"c:\program files\sharex\sharex.exe")));
        assert!(!windows.matches(Path::new(r"C:\Other\ShareX.exe")));
        let unix = StartupTarget { path: PathBuf::from("/opt/ShareX/sharex"), case_insensitive: false };
        assert!(unix.matches(Path::new("/opt/ShareX/sharex")));
        assert!(!unix.matches(Path::new("/opt/sharex/sharex")));
        assert_eq!(StartupTarget::current().unwrap().case_insensitive, cfg!(windows));
    }

    /// A mounted AppImage (`mount/usr/bin/sharex`), its file and another program's AppImage and mount.
    #[cfg(unix)]
    #[test]
    fn only_the_appimage_sharex_runs_from_is_started() {
        let root = sharex_test_support::temp_path("own appimage");
        let mount = root.join(".mount_ShareX");
        let other_mount = root.join(".mount_Other");
        std::fs::create_dir_all(mount.join("usr/bin")).unwrap();
        std::fs::create_dir_all(&other_mount).unwrap();
        let exe = mount.join("usr/bin/sharex");
        let ours = root.join("ShareX.AppImage");
        let other = root.join("Other.AppImage");
        for file in [&exe, &ours, &other] {
            std::fs::write(file, "").unwrap();
        }
        let launch = |appimage: Option<&Path>, appdir: Option<&Path>| {
            own_launch_path(appimage.map(|p| p.into()), appdir.map(|p| p.into()), Ok(exe.clone())).unwrap()
        };

        // Set and matching.
        assert_eq!(launch(Some(&ours), Some(&mount)), ours);
        // Unset, one or both.
        assert_eq!(launch(None, None), exe);
        assert_eq!(launch(Some(&ours), None), exe);
        assert_eq!(launch(None, Some(&mount)), exe);
        // Another AppImage's variables, inherited.
        assert_eq!(launch(Some(&other), Some(&other_mount)), exe);
        // A path with no file, or with a folder.
        assert_eq!(launch(Some(&root.join("Gone.AppImage")), Some(&mount)), exe);
        assert_eq!(launch(Some(&other_mount), Some(&mount)), exe);
        // Empty, relative, a mount that is gone, and the root, which holds everything.
        assert_eq!(launch(Some(Path::new("")), Some(&mount)), exe);
        assert_eq!(launch(Some(&ours), Some(Path::new(""))), exe);
        assert_eq!(launch(Some(Path::new("ShareX.AppImage")), Some(&mount)), exe);
        assert_eq!(launch(Some(&ours), Some(&root.join(".mount_gone"))), exe);
        assert_eq!(launch(Some(&other), Some(Path::new("/"))), exe);
        // A link out of the mount is judged by where it leads.
        std::os::unix::fs::symlink(&other, mount.join("usr/bin/link")).unwrap();
        assert_eq!(own_appimage(Some(ours.clone().into()), Some(mount.clone().into()), &mount.join("usr/bin/link")), None);
        // Without the running executable there is nothing to start.
        assert!(own_launch_path(Some(ours.into()), Some(mount.into()), Err(std::io::Error::other("no exe"))).is_err());
    }
}
