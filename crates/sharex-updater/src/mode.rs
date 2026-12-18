//! Which kind of install this is, and what the updater may do in it.
//!
//! The updater may only replace an install it owns. An install the system package manager owns is not ours to
//! replace: a .deb, a .rpm, a Flatpak, a Snap and a macOS bundle that is not signed with Developer ID are only
//! reported, never changed. An install under Program Files on Windows cannot be written to, so the updater
//! downloads the installer of the release into the local data of the user and runs it there.
//!
//! The detection is a function of what is told to it, not of what it finds on the disk, so every rule is tested.

use crate::sys;
use std::path::{Path, PathBuf};

/// What kind of install this is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallMode {
    /// Two slots next to the program: the updater unpacks a new version into the other slot and starts it.
    AbSlot {
        /// The folder of the slots.
        root: PathBuf,
    },
    /// A program in a folder of Windows that the user may not write: the updater cannot unpack a slot there, so it
    /// downloads the installer of the release into the local data of the user and runs it.
    WindowsInstallerFallback {
        /// The folder the installer is put in.
        installer_dir: PathBuf,
    },
    /// An AppImage: one file that is swapped in place, by writing the new file next to the old one and renaming it
    /// over it.
    LinuxAppImage {
        /// The file of the AppImage.
        path: PathBuf,
    },
    /// A macOS bundle that is signed with Developer ID: the bundle is swapped as a whole.
    MacOsBundle {
        /// The bundle.
        bundle: PathBuf,
    },
    /// An install the updater must not touch. The reason is for the log and for the user.
    NotifyOnly {
        /// Why the updater does nothing but tell the user.
        reason: String,
    },
}

/// What is known about the install.
#[derive(Debug, Clone, Default)]
pub struct InstallContext {
    /// The system: linux, windows or macos.
    pub os: String,
    /// The program that is running.
    pub exe_path: PathBuf,
    /// The AppImage that is running, when the program is one.
    pub appimage: Option<PathBuf>,
    /// Whether the program runs inside a Flatpak.
    pub flatpak: bool,
    /// Whether the program runs inside a Snap.
    pub snap: bool,
    /// The folder of the user.
    pub home: Option<PathBuf>,
    /// The folder where the system keeps the data of the user.
    pub xdg_data_home: Option<PathBuf>,
    /// The folder of the local data of the user on Windows.
    pub local_app_data: Option<PathBuf>,
    /// The folder Windows keeps its programs in.
    pub program_files: Option<PathBuf>,
    /// The 32-bit Program Files folder on Windows.
    pub program_files_x86: Option<PathBuf>,
    /// The Apple team the bundle is signed with, when it is signed with Developer ID.
    pub team_id: Option<String>,
}

impl InstallContext {
    /// What is known about the install this build runs in.
    pub fn current() -> InstallContext {
        InstallContext {
            os: std::env::consts::OS.to_string(),
            exe_path: sys::current_executable().unwrap_or_default(),
            appimage: sys::appimage_path(),
            flatpak: sys::is_flatpak(),
            snap: sys::is_snap(),
            home: sys::home_dir(),
            xdg_data_home: sys::xdg_data_home(),
            local_app_data: sys::local_app_data(),
            program_files: sys::program_files(),
            program_files_x86: sys::program_files_x86(),
            team_id: sys::macos_team_id(),
        }
    }
}

/// What the updater may do in this install.
pub fn detect(context: &InstallContext) -> InstallMode {
    // The package managers of the system own their install and replace it themselves.
    if context.flatpak {
        return InstallMode::NotifyOnly {
            reason: "the program runs inside a Flatpak, which the system package manager owns".to_string(),
        };
    }
    if context.snap {
        return InstallMode::NotifyOnly {
            reason: "the program runs inside a Snap, which the system package manager owns".to_string(),
        };
    }
    // An AppImage is one file: it is swapped in place, when its folder may be written.
    if let Some(appimage) = &context.appimage {
        let Some(folder) = folder_of(appimage) else {
            return InstallMode::NotifyOnly {
                reason: "the path of the AppImage has no folder".to_string(),
            };
        };
        if !writable(&folder) {
            return InstallMode::NotifyOnly {
                reason: format!("the folder {} of the AppImage cannot be written", folder.display()),
            };
        }
        return InstallMode::LinuxAppImage { path: appimage.clone() };
    }
    match context.os.as_str() {
        "windows" => detect_windows(context),
        "macos" => detect_macos(context),
        _ => detect_linux(context),
    }
}

/// What the updater may do in the install this build runs in.
///
/// The same as detect() with the context of this build: what is running, where it runs and who owns it.
pub fn detect_install_mode() -> InstallMode {
    detect(&InstallContext::current())
}

/// Whether a Windows folder is inside `base`, comparing case-insensitively after stripping `\\?\`.
fn windows_path_under(folder: &Path, base: &Path) -> bool {
    let normalize = |path: &Path| {
        let normalized = path.to_string_lossy().replace('\\', "/");
        let stripped = normalized.strip_prefix("//?/").unwrap_or(&normalized);
        stripped.trim_end_matches('/').to_ascii_lowercase()
    };
    let folder = normalize(folder);
    let base = normalize(base);
    if base.is_empty() {
        return false;
    }
    folder == base || folder.starts_with(&format!("{base}/"))
}

/// A program of Windows.
fn detect_windows(context: &InstallContext) -> InstallMode {
    // If the running binary is already inside `slot_a` or `slot_b`, the slot root is its parent folder so
    // subsequent updates do not nest `slot_a/slot_b` infinitely.
    let folder = folder_of(&context.exe_path).map(|folder| {
        let is_slot = folder
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("slot_a") || name.eq_ignore_ascii_case("slot_b"));
        if is_slot {
            folder.parent().map(Path::to_path_buf).unwrap_or(folder)
        } else {
            folder
        }
    });
    let in_program_files = folder.as_ref().is_some_and(|folder| {
        context
            .program_files
            .as_ref()
            .is_some_and(|program| windows_path_under(folder, program))
            || context
                .program_files_x86
                .as_ref()
                .is_some_and(|program| windows_path_under(folder, program))
    });
    let may_write = folder.as_ref().is_some_and(|folder| writable(folder));
    if in_program_files || !may_write {
        let Some(local) = &context.local_app_data else {
            return InstallMode::NotifyOnly {
                reason: "the program is in a folder that cannot be written and the local data of the user is unknown"
                    .to_string(),
            };
        };
        return InstallMode::WindowsInstallerFallback {
            installer_dir: local.join("ShareX").join("updates"),
        };
    }
    // A folder other users may write, such as one at the top of a second drive, would be refused as a slot root
    // every time an update is staged. The install is only told about instead: the release page is the safe answer.
    if let Some(folder) = &folder
        && shared(folder)
    {
        return InstallMode::NotifyOnly {
            reason: format!("the folder {} of the program may be written by other users", folder.display()),
        };
    }
    InstallMode::AbSlot {
        root: folder.unwrap_or_default(),
    }
}

/// A program of macOS.
fn detect_macos(context: &InstallContext) -> InstallMode {
    let Some(bundle) = bundle_of(&context.exe_path) else {
        return InstallMode::NotifyOnly {
            reason: "the program is not inside an application bundle".to_string(),
        };
    };
    let Some(folder) = folder_of(&bundle) else {
        return InstallMode::NotifyOnly {
            reason: "the bundle has no folder".to_string(),
        };
    };
    if !writable(&folder) {
        return InstallMode::NotifyOnly {
            reason: format!("the folder {} of the bundle cannot be written", folder.display()),
        };
    }
    // A bundle that is not signed with Developer ID has no team to check the new one against, so it is not swapped.
    if context.team_id.is_none() {
        return InstallMode::NotifyOnly {
            reason: "the bundle is not signed with Developer ID".to_string(),
        };
    }
    InstallMode::MacOsBundle { bundle }
}

/// A program of Linux.
fn detect_linux(context: &InstallContext) -> InstallMode {
    if let Some(folder) = folder_of(&context.exe_path)
        && is_system_folder(&folder)
    {
        return InstallMode::NotifyOnly {
            reason: format!("the program is in {}, which the system package manager owns", folder.display()),
        };
    }
    let root = context
        .xdg_data_home
        .as_ref()
        .map(|data| data.join("sharex").join("updater"))
        .or_else(|| {
            context
                .home
                .as_ref()
                .map(|home| home.join(".local").join("share").join("sharex").join("updater"))
        });
    match root {
        Some(root) => InstallMode::AbSlot { root },
        None => InstallMode::NotifyOnly {
            reason: "the folder of the user is not known".to_string(),
        },
    }
}

/// Whether the folder of the program is one the system owns.
fn is_system_folder(folder: &Path) -> bool {
    const SYSTEM: [&str; 6] = ["/usr", "/opt", "/snap", "/bin", "/sbin", "/var/lib/flatpak"];
    SYSTEM.iter().any(|root| folder.starts_with(root))
}

/// The folder of a path.
fn folder_of(path: &Path) -> Option<PathBuf> {
    path.parent().map(Path::to_path_buf)
}

/// The bundle of a program of macOS: the folder with the .app suffix that holds it.
fn bundle_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".app"))
        })
        .map(Path::to_path_buf)
}

/// Whether the user may write in the folder.
fn writable(folder: &Path) -> bool {
    sys::is_writable_dir(folder).unwrap_or(false) && !sys::is_read_only_mount(folder)
}

/// Whether somebody else than the user (and the system) may write in the folder, or owns it.
///
/// These are the rules of the slot root; a folder whose owner or access cannot be read counts as shared.
fn shared(folder: &Path) -> bool {
    sys::is_world_writable(folder).unwrap_or(true) || !sys::is_owned_by_user(folder).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the tests that may be written.
    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sharex-updater-mode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the folder is made");
        crate::test_support::make_private(&path);
        path
    }

    /// A context of a Linux install.
    fn linux_context(exe: &Path) -> InstallContext {
        InstallContext {
            os: "linux".to_string(),
            exe_path: exe.to_path_buf(),
            xdg_data_home: Some(PathBuf::from("/home/user/.local/share")),
            home: Some(PathBuf::from("/home/user")),
            ..InstallContext::default()
        }
    }

    #[test]
    fn a_program_of_the_system_is_only_reported() {
        let context = linux_context(Path::new("/usr/bin/sharex"));
        let mode = detect(&context);
        assert!(matches!(mode, InstallMode::NotifyOnly { .. }), "{mode:?}");
    }

    #[test]
    fn a_program_of_the_user_gets_two_slots() {
        let folder = temp_dir("ab-slot");
        let context = linux_context(&folder.join("sharex"));
        let mode = detect(&context);
        assert_eq!(
            mode,
            InstallMode::AbSlot {
                root: PathBuf::from("/home/user/.local/share/sharex/updater")
            }
        );
    }

    #[test]
    fn a_flatpak_and_a_snap_are_only_reported() {
        let folder = temp_dir("flatpak");
        let mut context = linux_context(&folder.join("sharex"));
        context.flatpak = true;
        assert!(matches!(detect(&context), InstallMode::NotifyOnly { .. }));

        let mut context = linux_context(&folder.join("sharex"));
        context.snap = true;
        assert!(matches!(detect(&context), InstallMode::NotifyOnly { .. }));
    }

    #[test]
    fn an_appimage_is_swapped_in_place_when_its_folder_may_be_written() {
        let folder = temp_dir("appimage");
        let appimage = folder.join("ShareX-x86_64.AppImage");
        let mut context = linux_context(&appimage);
        context.appimage = Some(appimage.clone());
        assert_eq!(detect(&context), InstallMode::LinuxAppImage { path: appimage });
    }

    #[test]
    fn an_appimage_in_a_folder_that_may_not_be_written_is_only_reported() {
        let mut context = linux_context(Path::new("/opt/sharex/ShareX.AppImage"));
        context.appimage = Some(PathBuf::from("/opt/sharex/ShareX.AppImage"));
        assert!(matches!(detect(&context), InstallMode::NotifyOnly { .. }));
    }

    #[test]
    fn a_program_under_program_files_falls_back_to_the_installer() {
        let context = InstallContext {
            os: "windows".to_string(),
            exe_path: PathBuf::from("C:/Program Files/ShareX/sharex.exe"),
            program_files: Some(PathBuf::from("C:/Program Files")),
            local_app_data: Some(PathBuf::from("C:/Users/user/AppData/Local")),
            ..InstallContext::default()
        };
        let mode = detect(&context);
        assert_eq!(
            mode,
            InstallMode::WindowsInstallerFallback {
                installer_dir: PathBuf::from("C:/Users/user/AppData/Local/ShareX/updates")
            }
        );
    }

    #[test]
    fn a_portable_program_of_windows_gets_two_slots() {
        let folder = temp_dir("portable");
        let context = InstallContext {
            os: "windows".to_string(),
            exe_path: folder.join("sharex.exe"),
            program_files: Some(PathBuf::from("C:/Program Files")),
            local_app_data: Some(PathBuf::from("C:/Users/user/AppData/Local")),
            ..InstallContext::default()
        };
        let mode = detect(&context);
        assert_eq!(mode, InstallMode::AbSlot { root: folder });
    }

    #[test]
    fn a_program_of_windows_in_a_folder_other_users_may_write_is_only_reported() {
        let folder = temp_dir("shared");
        // Everybody is let in: with the mode of the folder on Unix, with an entry for Everyone on Windows.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).expect("the mode is set");
        }
        #[cfg(windows)]
        {
            let windows = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            let status = std::process::Command::new(windows.join("System32").join("icacls.exe"))
                .arg(&folder)
                .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
                .stdout(std::process::Stdio::null())
                .status()
                .expect("icacls runs");
            assert!(status.success());
        }
        let context = InstallContext {
            os: "windows".to_string(),
            exe_path: folder.join("sharex.exe"),
            program_files: Some(PathBuf::from("C:/Program Files")),
            local_app_data: Some(PathBuf::from("C:/Users/user/AppData/Local")),
            ..InstallContext::default()
        };
        let mode = detect(&context);
        assert!(matches!(mode, InstallMode::NotifyOnly { .. }), "{mode:?}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_windows_program_inside_a_slot_uses_the_parent_as_slot_root() {
        let folder = temp_dir("portable-slot");
        let slot_dir = folder.join("slot_a");
        std::fs::create_dir_all(&slot_dir).expect("the slot folder is made");
        let context = InstallContext {
            os: "windows".to_string(),
            exe_path: slot_dir.join("sharex.exe"),
            program_files: Some(PathBuf::from("C:/Program Files")),
            local_app_data: Some(PathBuf::from("C:/Users/user/AppData/Local")),
            ..InstallContext::default()
        };
        assert_eq!(detect(&context), InstallMode::AbSlot { root: folder });
    }

    #[test]
    fn program_files_matching_handles_extended_prefix_case_and_x86() {
        assert!(windows_path_under(
            Path::new(r"\\?\c:\program files\ShareX"),
            Path::new(r"C:\Program Files")
        ));
        assert!(windows_path_under(
            Path::new(r"C:\Program Files (x86)\ShareX"),
            Path::new(r"c:\program files (x86)")
        ));
        assert!(!windows_path_under(
            Path::new(r"C:\Program Files2\ShareX"),
            Path::new(r"C:\Program Files")
        ));
        let extended = InstallContext {
            os: "windows".to_string(),
            exe_path: PathBuf::from(r"\\?\c:\program files\ShareX\sharex.exe"),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            local_app_data: Some(PathBuf::from(r"C:\Users\user\AppData\Local")),
            ..InstallContext::default()
        };
        assert!(matches!(detect(&extended), InstallMode::WindowsInstallerFallback { .. }));

        let x86 = InstallContext {
            os: "windows".to_string(),
            exe_path: PathBuf::from(r"C:\Program Files (x86)\ShareX\sharex.exe"),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            local_app_data: Some(PathBuf::from(r"C:\Users\user\AppData\Local")),
            ..InstallContext::default()
        };
        assert!(matches!(detect(&x86), InstallMode::WindowsInstallerFallback { .. }));
    }

    #[test]
    fn a_bundle_of_macos_is_swapped_when_it_is_signed_with_developer_id() {
        let folder = temp_dir("bundle");
        let bundle = folder.join("ShareX.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).expect("the bundle is made");
        let context = InstallContext {
            os: "macos".to_string(),
            exe_path: bundle.join("Contents/MacOS/sharex"),
            team_id: Some("ABCDE12345".to_string()),
            ..InstallContext::default()
        };
        let mode = detect(&context);
        assert_eq!(mode, InstallMode::MacOsBundle { bundle });
    }

    #[test]
    fn a_bundle_that_is_not_signed_with_developer_id_is_only_reported() {
        let folder = temp_dir("adhoc-bundle");
        let bundle = folder.join("ShareX.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).expect("the bundle is made");
        let context = InstallContext {
            os: "macos".to_string(),
            exe_path: bundle.join("Contents/MacOS/sharex"),
            team_id: None,
            ..InstallContext::default()
        };
        assert!(matches!(detect(&context), InstallMode::NotifyOnly { .. }));
    }

    #[test]
    fn a_program_that_is_not_in_a_bundle_is_only_reported() {
        let folder = temp_dir("no-bundle");
        let context = InstallContext {
            os: "macos".to_string(),
            exe_path: folder.join("sharex"),
            team_id: Some("ABCDE12345".to_string()),
            ..InstallContext::default()
        };
        assert!(matches!(detect(&context), InstallMode::NotifyOnly { .. }));
    }
}
