//! macOS and Linux register the native messaging host with a manifest file in a folder each browser reads, instead of
//! a registry key (#500, D074). The folders and the manifest are worked out here from a home folder, without touching
//! the system, so the macOS layout is tested on Linux too; `sys::shell::NATIVE_MESSAGING` picks this system's layout.

use super::Browser;
use sharex_l10n::{main as m, tr};
use std::path::{Path, PathBuf};

/// Where the browsers read native messaging manifests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `~/.config/<browser>/NativeMessagingHosts`, `~/.mozilla/native-messaging-hosts`.
    Linux,
    /// `~/Library/Application Support/<browser>/NativeMessagingHosts`, `.../Mozilla/NativeMessagingHosts`.
    MacOs,
}

/// The Chrome-family browsers' configuration folders under the home folder: Google Chrome first, then the others
/// `install-linux.sh` knows too.
pub fn chrome_family_folders(home: &Path, layout: Layout) -> Vec<PathBuf> {
    match layout {
        Layout::Linux => {
            // The browsers keep their folders under `$XDG_CONFIG_HOME` when it is set. A home that is not the user's own
            // (a test's) has its own.
            let own = dirs::home_dir().is_some_and(|own| own == home);
            let config = own.then(dirs::config_dir).flatten().unwrap_or_else(|| home.join(".config"));
            let folders = ["google-chrome", "chromium", "BraveSoftware/Brave-Browser", "microsoft-edge", "google-chrome-beta", "google-chrome-unstable", "vivaldi"];
            folders.iter().map(|f| config.join(f)).collect()
        }
        Layout::MacOs => {
            let support = home.join("Library/Application Support");
            let folders = ["Google/Chrome", "Chromium", "BraveSoftware/Brave-Browser", "Microsoft Edge", "Google/Chrome Beta", "Google/Chrome Dev", "Vivaldi"];
            folders.iter().map(|f| support.join(f)).collect()
        }
    }
}

/// The host name, which is also the manifest's file name without `.json` (the browsers look the file up by name).
pub fn host_name(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => "com.getsharex.sharex",
        Browser::Firefox => "ShareX",
    }
}

/// Every manifest file a browser could read, whether or not the browser is installed: what turning off removes.
pub fn all_manifests(home: &Path, layout: Layout, browser: Browser) -> Vec<PathBuf> {
    let file = format!("{}.json", host_name(browser));
    match browser {
        Browser::Chrome => chrome_family_folders(home, layout).into_iter().map(|f| f.join("NativeMessagingHosts").join(&file)).collect(),
        Browser::Firefox => match layout {
            // Firefox, LibreWolf and Waterfox.
            Layout::Linux => [".mozilla", ".librewolf", ".waterfox"].iter().map(|f| home.join(f).join("native-messaging-hosts").join(&file)).collect(),
            Layout::MacOs => vec![home.join("Library/Application Support/Mozilla/NativeMessagingHosts").join(file)],
        },
    }
}

/// The folder that is there once the browser has run for this user, for each manifest of [`all_manifests`]: the
/// Chrome-family browsers' configuration folders, and Firefox's profiles folder (`~/.mozilla/firefox`,
/// `~/Library/Application Support/Firefox`). [`target_manifests`] doesn't ask for Google Chrome's or Firefox's on
/// Linux: Firefox 147 and later start new profiles in `$XDG_CONFIG_HOME/mozilla/firefox` but still read
/// `~/.mozilla/native-messaging-hosts`.
fn installed_folders(home: &Path, layout: Layout, browser: Browser) -> Vec<PathBuf> {
    match browser {
        Browser::Chrome => chrome_family_folders(home, layout),
        Browser::Firefox => match layout {
            Layout::Linux => [".mozilla/firefox", ".librewolf", ".waterfox"].iter().map(|f| home.join(f)).collect(),
            Layout::MacOs => vec![home.join("Library/Application Support/Firefox")],
        },
    }
}

/// The manifests turning on writes. On Linux: Google Chrome's and Firefox's always, and the other browsers' when that
/// browser's configuration folder is there. On macOS: those of the browsers whose folder is there,
/// so ShareX never creates a browser's own folder (macOS 27 refuses to create `~/Library/Application
/// Support/Google/Chrome`, #1530); only the `NativeMessagingHosts` folder, and Firefox's `Mozilla` above it, are
/// created. The box reads as on when there is at least one and every one points at this host, so a browser installed
/// later shows the box off until it is ticked again.
pub fn target_manifests(home: &Path, layout: Layout, browser: Browser) -> Vec<PathBuf> {
    let always = |i: usize| layout == Layout::Linux && i == 0;
    all_manifests(home, layout, browser)
        .into_iter()
        .zip(installed_folders(home, layout, browser))
        .enumerate()
        .filter(|(i, (_, folder))| always(*i) || folder.is_dir())
        .map(|(_, (m, _))| m)
        .collect()
}

/// The error turning on shows when none of the browsers is there (macOS only: Linux always has a manifest to write).
pub fn not_installed(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => tr(m::IntegrationHelpers_ChromeNotFound),
        Browser::Firefox => tr(m::IntegrationHelpers_FirefoxNotFound),
    }
}

/// The manifest the build ships for Windows (`crates/sharex-native-messaging-host/assets`), which names the host, its
/// description and the extension allowed to talk to it.
fn asset(browser: Browser) -> &'static str {
    match browser {
        Browser::Chrome => include_str!("../../../sharex-native-messaging-host/assets/host-manifest-chrome.json"),
        Browser::Firefox => include_str!("../../../sharex-native-messaging-host/assets/host-manifest-firefox.json"),
    }
}

/// The manifest to write: the Windows one with `path` set to the host's absolute path (the browsers take a relative
/// path on Windows only).
pub fn manifest_json(browser: Browser, host: &Path) -> String {
    let mut manifest: serde_json::Value = serde_json::from_str(asset(browser)).expect("the shipped manifest is JSON");
    manifest["path"] = serde_json::Value::String(host.to_string_lossy().into_owned());
    let mut text = serde_json::to_string_pretty(&manifest).expect("a JSON value serializes");
    text.push('\n');
    text
}

/// The native messaging host, next to ShareX's executable.
pub fn host_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("sharex-native-messaging-host{}", std::env::consts::EXE_SUFFIX))
}

/// Whether `manifest` is a regular file (not a symlink) for this browser's host that starts `host`.
fn points_at(manifest: &Path, browser: Browser, host: &Path) -> bool {
    if !std::fs::symlink_metadata(manifest).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(manifest) else { return false };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    value["name"] == host_name(browser) && value["path"].as_str().is_some_and(|p| Path::new(p) == host)
}

/// The box's state: every manifest turning on would write is there and starts this host.
pub fn is_registered_in(home: &Path, layout: Layout, browser: Browser, host: &Path) -> bool {
    let targets = target_manifests(home, layout, browser);
    !targets.is_empty() && targets.iter().all(|m| points_at(m, browser, host))
}

/// Whether any manifest in any folder starts this host: after turning on failed part of the way, the box stays on
/// while one does, so unticking can remove it.
pub fn is_partly_registered_in(home: &Path, layout: Layout, browser: Browser, host: &Path) -> bool {
    all_manifests(home, layout, browser).iter().any(|m| points_at(m, browser, host))
}

/// Removes the manifests from every folder (regular files only) and, when `on`, writes them again pointing at `host`,
/// as the C# app removes the key before writing it. Turning on with no browser installed removes a manifest an
/// earlier build left, writes nothing and says so. Every file is tried, so one browser's folder refusing the write
/// doesn't keep the others from being registered; the error names each file that failed, one per line.
pub fn set_in(home: &Path, layout: Layout, browser: Browser, host: &Path, on: bool) -> Result<(), String> {
    let targets = target_manifests(home, layout, browser);
    let mut errors = Vec::new();
    let mut not_removed = Vec::new();
    for manifest in all_manifests(home, layout, browser) {
        if std::fs::symlink_metadata(&manifest).is_ok_and(|m| m.is_file())
            && let Err(e) = std::fs::remove_file(&manifest)
        {
            errors.push(format!("{}: {e}", manifest.display()));
            not_removed.push(manifest);
        }
    }
    if on && targets.is_empty() {
        errors.insert(0, not_installed(browser).to_string());
    } else if on {
        let contents = manifest_json(browser, host);
        for manifest in targets.iter().filter(|m| !not_removed.contains(m)) {
            if let Err(e) = write(manifest, &contents) {
                errors.push(format!("{}: {e}", manifest.display()));
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

/// Writes through a temp file in the same folder and a rename, so a browser never reads half a manifest. Anything still
/// in the way (a symlink, a folder) is left alone.
fn write(path: &Path, contents: &str) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, tr(m::IntegrationHelpers_FileInTheWay)));
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".sharex-{}.tmp", std::process::id()));
    let result = std::fs::write(&temp, contents).and_then(|()| sharex_files::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The host this copy registers, or why none can be: an AppImage's executable is in a mount that is gone when it
/// exits, and a Flatpak's or Snap's is a path only the sandbox sees. `exists` says whether the host file is there.
pub fn resolve_host(appimage: bool, sandboxed: bool, exe: std::io::Result<PathBuf>, exists: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    if appimage {
        return Err(tr(m::IntegrationHelpers_BrowserExtensionAppImage).into());
    }
    if sandboxed {
        return Err(tr(m::IntegrationHelpers_BrowserExtensionSandbox).into());
    }
    let host = host_path(&exe.map_err(|e| e.to_string())?);
    if !exists(&host) {
        return Err(format!("{} {}", tr(sharex_l10n::helpers::Helpers_OpenFile_File_not_exist_), host.display()));
    }
    Ok(host)
}

fn current_host() -> Result<PathBuf, String> {
    // The AppImage is told by the program that is running: the launcher of an AppImage is a path under the
    // mount of the AppImage, and that path is gone when the program exits. Only when this copy runs from an
    // AppImage: another program's `$APPIMAGE` may be inherited.
    let (appimage, appdir) = crate::sys::startup::appimage_variables();
    let is_appimage = std::env::current_exe()
        .ok()
        .and_then(|exe| crate::sys::startup::own_appimage(appimage, appdir, &exe))
        .is_some();
    // The host is registered next to the launcher, so that the path of it does not change with the slot.
    let exe = match sharex_core::paths::effective_executable_path() {
        Some(path) => Ok(path),
        None => Err(std::io::Error::new(std::io::ErrorKind::NotFound, tr(m::IntegrationHelpers_ExecutablePathUnknown))),
    };
    let sandboxed = Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some_and(|s| !s.is_empty());
    resolve_host(is_appimage, sandboxed, exe, Path::is_file)
}

/// Whether the host is registered for this browser for the current user.
pub fn enabled(layout: Layout, browser: Browser) -> bool {
    let (Some(home), Ok(host)) = (dirs::home_dir(), current_host()) else { return false };
    is_registered_in(&home, layout, browser, &host)
}

/// Whether any manifest for this browser starts this host (see [`is_partly_registered_in`]).
pub fn partly_enabled(layout: Layout, browser: Browser) -> bool {
    let (Some(home), Ok(host)) = (dirs::home_dir(), current_host()) else { return false };
    is_partly_registered_in(&home, layout, browser, &host)
}

/// Registers or removes the host; the error is shown to the user. Turning off works without a host.
pub fn set(layout: Layout, browser: Browser, on: bool) -> Result<(), String> {
    let Some(home) = dirs::home_dir() else { return Err(tr(m::IntegrationHelpers_HomeFolderNotFound).into()) };
    let host = match current_host() {
        Ok(host) => host,
        Err(_) if !on => PathBuf::new(),
        Err(e) => return Err(e),
    };
    let result = set_in(&home, layout, browser, &host, on);
    if let Err(e) = &result {
        log::error!("{browser:?} native messaging host: {e}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(test: &str) -> PathBuf {
        sharex_test_support::temp_dir(format!("native messaging {test}"))
    }

    fn read(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_manifests_match_the_windows_ones_with_the_hosts_absolute_path() {
        let host = Path::new("/opt/Share X/sharex-native-messaging-host");
        let chrome: serde_json::Value = serde_json::from_str(&manifest_json(Browser::Chrome, host)).unwrap();
        assert_eq!(
            chrome,
            serde_json::json!({
                "name": "com.getsharex.sharex",
                "description": "ShareX",
                "path": "/opt/Share X/sharex-native-messaging-host",
                "type": "stdio",
                "allowed_origins": ["chrome-extension://nlkoigbdolhchiicbonbihbphgamnaoc/"]
            })
        );
        let firefox: serde_json::Value = serde_json::from_str(&manifest_json(Browser::Firefox, host)).unwrap();
        assert_eq!(
            firefox,
            serde_json::json!({
                "name": "ShareX",
                "description": "ShareX",
                "path": "/opt/Share X/sharex-native-messaging-host",
                "type": "stdio",
                "allowed_extensions": ["firefox@getsharex.com"]
            })
        );
        #[cfg(not(windows))]
        assert_eq!(host_path(Path::new("/opt/Share X/sharex")), host);
    }

    #[test]
    fn the_manifest_folders_are_each_browsers_own_on_linux_and_macos() {
        let home = Path::new("/home/me");
        assert_eq!(
            all_manifests(home, Layout::Linux, Browser::Chrome),
            [
                "/home/me/.config/google-chrome/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/chromium/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/microsoft-edge/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/google-chrome-beta/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/google-chrome-unstable/NativeMessagingHosts/com.getsharex.sharex.json",
                "/home/me/.config/vivaldi/NativeMessagingHosts/com.getsharex.sharex.json",
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            all_manifests(home, Layout::Linux, Browser::Firefox),
            [
                "/home/me/.mozilla/native-messaging-hosts/ShareX.json",
                "/home/me/.librewolf/native-messaging-hosts/ShareX.json",
                "/home/me/.waterfox/native-messaging-hosts/ShareX.json",
            ]
            .map(PathBuf::from)
        );
        let home = Path::new("/Users/me");
        assert_eq!(
            all_manifests(home, Layout::MacOs, Browser::Chrome),
            [
                "/Users/me/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/Chromium/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/Microsoft Edge/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/Google/Chrome Beta/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/Google/Chrome Dev/NativeMessagingHosts/com.getsharex.sharex.json",
                "/Users/me/Library/Application Support/Vivaldi/NativeMessagingHosts/com.getsharex.sharex.json",
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            all_manifests(home, Layout::MacOs, Browser::Firefox),
            [PathBuf::from("/Users/me/Library/Application Support/Mozilla/NativeMessagingHosts/ShareX.json")]
        );
    }

    #[test]
    fn chrome_and_the_installed_chromium_browsers_are_registered_and_read_back() {
        let layout = Layout::MacOs;
        let home = temp_home("macos");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        let all = all_manifests(&home, layout, Browser::Chrome);
        let folders = chrome_family_folders(&home, layout);
        // No browser installed: turning on says so, reads as off and creates no folder (#1530).
        assert_eq!(set_in(&home, layout, Browser::Chrome, host, true).unwrap_err(), not_installed(Browser::Chrome));
        assert!(!is_registered_in(&home, layout, Browser::Chrome, host));
        assert!(folders.iter().all(|f| !f.exists()) && !folders[0].parent().unwrap().exists());
        // Brave is installed (its folder is there); Chrome, Chromium and Edge are not.
        std::fs::create_dir_all(&folders[2]).unwrap();
        assert!(!is_registered_in(&home, layout, Browser::Chrome, host));
        set_in(&home, layout, Browser::Chrome, host, true).unwrap();
        assert!(!all[0].exists() && !all[1].exists() && all[2].is_file() && !all[3].exists());
        assert!(!folders[0].exists() && !folders[1].exists() && !folders[3].exists());
        assert_eq!(read(&all[2])["path"], "/opt/ShareX/sharex-native-messaging-host");
        assert!(is_registered_in(&home, layout, Browser::Chrome, host));
        // Another copy's host reads as off.
        assert!(!is_registered_in(&home, layout, Browser::Chrome, Path::new("/elsewhere/sharex-native-messaging-host")));
        // A browser installed later shows the box off until it is ticked again.
        std::fs::create_dir_all(&folders[3]).unwrap();
        assert!(!is_registered_in(&home, layout, Browser::Chrome, host));
        set_in(&home, layout, Browser::Chrome, host, true).unwrap();
        assert!(all[3].is_file() && is_registered_in(&home, layout, Browser::Chrome, host));
        // Turning off removes every manifest and leaves the browsers' folders.
        set_in(&home, layout, Browser::Chrome, host, false).unwrap();
        assert!(all.iter().all(|m| !m.exists()) && folders[2].is_dir());
        assert!(!is_registered_in(&home, layout, Browser::Chrome, host));
    }

    #[test]
    fn on_linux_google_chrome_and_firefox_are_registered_without_their_folders() {
        let layout = Layout::Linux;
        let home = temp_home("linux");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        let all = all_manifests(&home, layout, Browser::Chrome);
        let folders = chrome_family_folders(&home, layout);
        // Google Chrome's manifest is written whether or not Chrome has run, the others' only with their folder.
        std::fs::create_dir_all(&folders[2]).unwrap();
        set_in(&home, layout, Browser::Chrome, host, true).unwrap();
        assert!(all[0].is_file() && !all[1].exists() && all[2].is_file() && !all[3].exists());
        assert!(is_registered_in(&home, layout, Browser::Chrome, host));
        set_in(&home, layout, Browser::Chrome, host, false).unwrap();
        assert!(all.iter().all(|m| !m.exists()));
        // Firefox 147 and later keep a new user's profiles in ~/.config/mozilla/firefox and never create
        // ~/.mozilla/firefox, but read ~/.mozilla/native-messaging-hosts: the manifest is written anyway.
        std::fs::create_dir_all(home.join(".config/mozilla/firefox")).unwrap();
        let firefox = home.join(".mozilla/native-messaging-hosts/ShareX.json");
        set_in(&home, layout, Browser::Firefox, host, true).unwrap();
        assert!(firefox.is_file() && !home.join(".mozilla/firefox").exists());
        assert!(is_registered_in(&home, layout, Browser::Firefox, host));
        set_in(&home, layout, Browser::Firefox, host, false).unwrap();
        assert!(!firefox.exists());
        // A manifest an earlier build wrote, with no Firefox folder at all, reads as on, so unticking removes it.
        let _ = std::fs::remove_dir_all(home.join(".config/mozilla"));
        std::fs::write(&firefox, manifest_json(Browser::Firefox, host)).unwrap();
        assert!(is_registered_in(&home, layout, Browser::Firefox, host));
        set_in(&home, layout, Browser::Firefox, host, false).unwrap();
        assert!(!firefox.exists());
    }

    #[test]
    fn a_browser_folder_that_refuses_the_write_does_not_stop_the_others() {
        let layout = Layout::MacOs;
        let home = temp_home("refused");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        let all = all_manifests(&home, layout, Browser::Chrome);
        let folders = chrome_family_folders(&home, layout);
        // Chrome's folder is there but `NativeMessagingHosts` can't be created in it; Brave and Edge are fine.
        for folder in [&folders[0], &folders[2], &folders[3]] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(folders[0].join("NativeMessagingHosts"), "").unwrap();
        let error = set_in(&home, layout, Browser::Chrome, host, true).unwrap_err();
        assert!(error.starts_with(&format!("{}: ", all[0].display())) && !error.contains('\n'), "{error}");
        assert!(all[2].is_file() && all[3].is_file());
        assert!(!is_registered_in(&home, layout, Browser::Chrome, host));
        // Brave's and Edge's were written, so the box stays on and unticking removes them.
        assert!(is_partly_registered_in(&home, layout, Browser::Chrome, host));
        set_in(&home, layout, Browser::Chrome, host, false).unwrap();
        assert!(!all[2].exists() && !all[3].exists());
        assert!(!is_partly_registered_in(&home, layout, Browser::Chrome, host));
    }

    #[test]
    fn turning_on_with_no_browser_removes_a_manifest_an_earlier_build_left() {
        let layout = Layout::MacOs;
        let home = temp_home("leftover");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        // An earlier build wrote Firefox's manifest, which sits outside Firefox's own folder, before Firefox had run.
        let firefox = &all_manifests(&home, layout, Browser::Firefox)[0];
        std::fs::create_dir_all(firefox.parent().unwrap()).unwrap();
        std::fs::write(firefox, manifest_json(Browser::Firefox, host)).unwrap();
        assert!(target_manifests(&home, layout, Browser::Firefox).is_empty());
        assert!(!is_registered_in(&home, layout, Browser::Firefox, host));
        assert!(is_partly_registered_in(&home, layout, Browser::Firefox, host));
        // Ticking says Firefox wasn't found, removes the manifest first and leaves the box off.
        assert_eq!(set_in(&home, layout, Browser::Firefox, host, true).unwrap_err(), not_installed(Browser::Firefox));
        assert!(!firefox.exists() && !is_partly_registered_in(&home, layout, Browser::Firefox, host));
    }

    #[test]
    fn firefox_is_registered_in_its_one_folder_and_removed_again() {
        let home = temp_home("firefox");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        let manifest = home.join(".mozilla/native-messaging-hosts/ShareX.json");
        set_in(&home, Layout::Linux, Browser::Firefox, host, true).unwrap();
        assert_eq!(read(&manifest)["allowed_extensions"][0], "firefox@getsharex.com");
        assert!(is_registered_in(&home, Layout::Linux, Browser::Firefox, host));
        // A manifest naming another host is not ShareX's Firefox registration.
        std::fs::write(&manifest, manifest_json(Browser::Chrome, host)).unwrap();
        assert!(!is_registered_in(&home, Layout::Linux, Browser::Firefox, host));
        set_in(&home, Layout::Linux, Browser::Firefox, host, false).unwrap();
        assert!(!manifest.exists());
    }

    #[test]
    fn firefox_on_macos_creates_the_mozilla_folder_once_firefox_has_run() {
        let home = temp_home("firefox macos");
        let host = Path::new("/Applications/ShareX.app/Contents/MacOS/sharex-native-messaging-host");
        let support = home.join("Library/Application Support");
        assert!(set_in(&home, Layout::MacOs, Browser::Firefox, host, true).is_err());
        std::fs::create_dir_all(support.join("Firefox")).unwrap();
        set_in(&home, Layout::MacOs, Browser::Firefox, host, true).unwrap();
        assert!(support.join("Mozilla/NativeMessagingHosts/ShareX.json").is_file());
        assert!(is_registered_in(&home, Layout::MacOs, Browser::Firefox, host));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_manifest_is_neither_read_nor_replaced_nor_removed() {
        let home = temp_home("symlink");
        let host = Path::new("/opt/ShareX/sharex-native-messaging-host");
        let manifest = home.join(".mozilla/native-messaging-hosts/ShareX.json");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::create_dir_all(home.join(".mozilla/firefox")).unwrap();
        let real = home.join("real.json");
        std::fs::write(&real, manifest_json(Browser::Firefox, host)).unwrap();
        std::os::unix::fs::symlink(&real, &manifest).unwrap();
        assert!(!is_registered_in(&home, Layout::Linux, Browser::Firefox, host));
        assert!(set_in(&home, Layout::Linux, Browser::Firefox, host, true).is_err());
        set_in(&home, Layout::Linux, Browser::Firefox, host, false).unwrap();
        assert!(std::fs::symlink_metadata(&manifest).is_ok() && real.is_file());
    }

    #[cfg(not(windows))]
    #[test]
    fn a_missing_host_an_appimage_or_a_sandbox_registers_nothing() {
        let exe = || Ok(PathBuf::from("/opt/ShareX/sharex"));
        assert_eq!(resolve_host(false, false, exe(), |_| true).unwrap(), Path::new("/opt/ShareX/sharex-native-messaging-host"));
        assert_eq!(resolve_host(false, false, exe(), |_| false).unwrap_err(), "File does not exist: /opt/ShareX/sharex-native-messaging-host");
        assert!(resolve_host(true, false, exe(), |_| true).unwrap_err().contains("AppImage"));
        assert!(resolve_host(false, true, exe(), |_| true).unwrap_err().contains("Flatpak"));
    }
}
