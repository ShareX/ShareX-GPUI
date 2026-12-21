//! Shell integration (`IntegrationHelpers`): the Explorer context menu entries, the "Send to" shortcut and the
//! `.sxcu` and `.sxie` file associations.
//!
//! The keys, values and command lines are worked out here, without touching the system, so they are tested on every
//! platform. They are written through a [`Registry`]: the current user's hive on Windows (`sys::shell`), a map in
//! the tests. The C# app runs on Windows only, so on macOS and Linux [`crate::sys::shell::AVAILABLE`] is false and the
//! Integration page shows none of these options; the browser extensions' native messaging host is registered there
//! with manifest files instead ([`native_messaging`]).

use crate::sys::shell as sys;
use sharex_l10n::{main as m, tr};
use std::path::{Path, PathBuf};

/// Reads and writes `REG_SZ` values under one root (`RegistryHelpers` on `HKEY_CURRENT_USER`). `name` is `None`
/// for a key's default value.
pub trait Registry {
    /// The string value, or `None` when the key or value is missing or is not a string (`GetValueString`).
    fn get_string(&self, path: &str, name: Option<&str>) -> Option<String>;
    /// Creates the key and any missing parents and sets a `REG_SZ` value (`CreateRegistry`).
    fn set_string(&mut self, path: &str, name: Option<&str>, value: &str) -> std::io::Result<()>;
    /// Deletes the key and everything under it; a missing key is not an error (`DeleteSubKeyTree(path, false)`).
    fn delete_tree(&mut self, path: &str) -> std::io::Result<()>;
}

/// The options of the Integration page's Windows card that write registry keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellMenu {
    /// "Upload with ShareX" on every file and folder (`ShellContextMenu`).
    Upload,
    /// "Edit with ShareX Image editor" on images (`EditWithShareX`).
    ImageEditor,
    /// "Edit with ShareX Photo editor" on images (`EditWithShareXPhotoEditor`).
    PhotoEditor,
}

/// The file types ShareX opens itself, registered at startup (`FileTypeRegistration.RegisterMissingExtensions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    /// `.sxcu`, imported with `-CustomUploader`.
    CustomUploader,
    /// `.sxie`, imported with `-ImageEffect`.
    ImageEffect,
}

/// The executable the entries start, as the C# app writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppLocation {
    /// `ApplicationPath`: the executable's path in quotes.
    pub application: String,
    /// `FileIconPath`: `ShareX_File_Icon.ico` in the executable's folder, in quotes.
    pub file_icon: String,
}

impl AppLocation {
    pub fn new(exe: &Path) -> Self {
        // Split on either separator, so the Windows values are the same when the tests run elsewhere.
        let exe = exe.to_string_lossy();
        let icon = match exe.rfind(['\\', '/']) {
            Some(i) => format!("{}ShareX_File_Icon.ico", &exe[..=i]),
            None => "ShareX_File_Icon.ico".to_string(),
        };
        AppLocation { application: format!("\"{exe}\""), file_icon: format!("\"{icon}\"") }
    }

    /// The program to start (`Environment.ProcessPath`): the launcher and not the copy of the program in a slot, as
    /// the Send To shortcut and the browser hosts use, so the commands outlive an update. The file icon stays the one
    /// next to the running program, which ships beside it.
    pub fn current() -> Option<Self> {
        let exe = sharex_core::paths::effective_executable_path()?;
        let running = std::env::current_exe().ok()?;
        Some(AppLocation { file_icon: Self::new(&running).file_icon, ..Self::new(&exe) })
    }
}

/// One value to write: the key, the value name (`None` for the default value) and the data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub path: String,
    pub name: Option<&'static str>,
    pub data: String,
}

impl Value {
    fn default(path: impl Into<String>, data: impl Into<String>) -> Self {
        Value { path: path.into(), name: None, data: data.into() }
    }

    fn named(path: impl Into<String>, name: &'static str, data: impl Into<String>) -> Self {
        Value { path: path.into(), name: Some(name), data: data.into() }
    }
}

/// What one option writes, removes and checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Written in this order when the option is turned on.
    pub values: Vec<Value>,
    /// Deleted, with everything under them, when the option is turned off and before it is written again.
    pub keys: Vec<String>,
    /// The option is on when each of these default values equals its data, ignoring case (`CheckStringValue`).
    pub checks: Vec<Value>,
    /// Tell the shell that file associations changed after writing (`SHChangeNotify(SHCNE_ASSOCCHANGED)`).
    pub notify_associations: bool,
}

const SHELL_EXT_MENU_FILES: &str = r"Software\Classes\*\shell\ShareX";
const SHELL_EXT_MENU_DIRECTORY: &str = r"Software\Classes\Directory\shell\ShareX";
const SHELL_EXT_EDIT_IMAGE: &str = r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor";
const SHELL_EXT_PHOTO_EDITOR_IMAGE: &str = r"Software\Classes\SystemFileAssociations\image\shell\ShareXPhotoEditor";

/// The registry entries of a context menu option. `description` is the menu text in the current language.
pub fn shell_menu_entry(menu: ShellMenu, app: &AppLocation, description: &str) -> Entry {
    let icon = format!("{},0", app.application);
    let verb = |key: &str, command: String| {
        let command_key = format!(r"{key}\command");
        (
            vec![Value::default(key, description), Value::named(key, "Icon", icon.clone()), Value::default(&command_key, command.clone())],
            Value::default(command_key, command),
        )
    };
    match menu {
        ShellMenu::Upload => {
            // `ShellExtPath`: the file or folder alone, which the command line uploads.
            let command = format!("{} \"%1\"", app.application);
            let (mut values, files_check) = verb(SHELL_EXT_MENU_FILES, command.clone());
            let (directory_values, directory_check) = verb(SHELL_EXT_MENU_DIRECTORY, command);
            values.extend(directory_values);
            Entry {
                values,
                keys: vec![SHELL_EXT_MENU_FILES.into(), SHELL_EXT_MENU_DIRECTORY.into()],
                checks: vec![files_check, directory_check],
                notify_associations: false,
            }
        }
        ShellMenu::ImageEditor => {
            let (values, check) = verb(SHELL_EXT_EDIT_IMAGE, format!("{} -ImageEditor \"%1\"", app.application));
            Entry { values, keys: vec![SHELL_EXT_EDIT_IMAGE.into()], checks: vec![check], notify_associations: false }
        }
        ShellMenu::PhotoEditor => {
            let (values, check) = verb(SHELL_EXT_PHOTO_EDITOR_IMAGE, format!("{} -PhotoEditor \"%1\"", app.application));
            Entry { values, keys: vec![SHELL_EXT_PHOTO_EDITOR_IMAGE.into()], checks: vec![check], notify_associations: false }
        }
    }
}

/// The registry entries of a file type: the extension's class, its name, icon and open command.
pub fn file_type_entry(file_type: FileType, app: &AppLocation) -> Entry {
    let (extension, class, name, switch) = match file_type {
        FileType::CustomUploader => (".sxcu", "ShareX.sxcu", "ShareX custom uploader", "-CustomUploader"),
        FileType::ImageEffect => (".sxie", "ShareX.sxie", "ShareX image effect", "-ImageEffect"),
    };
    let extension_key = format!(r"Software\Classes\{extension}");
    let class_key = format!(r"Software\Classes\{class}");
    let command_key = format!(r"{class_key}\shell\open\command");
    let command = format!("{} {switch} \"%1\"", app.application);
    Entry {
        values: vec![
            Value::default(&extension_key, class),
            Value::default(&class_key, name),
            Value::default(format!(r"{class_key}\DefaultIcon"), app.file_icon.clone()),
            Value::default(&command_key, command.clone()),
        ],
        keys: vec![extension_key.clone(), class_key],
        checks: vec![Value::default(extension_key, class), Value::default(command_key, command)],
        notify_associations: true,
    }
}

/// `string.Equals(a, b, StringComparison.OrdinalIgnoreCase)`: each character compared by its simple uppercase form.
pub fn eq_ordinal_ignore_case(a: &str, b: &str) -> bool {
    fn upper(c: char) -> char {
        let mut it = c.to_uppercase();
        match (it.next(), it.next()) {
            (Some(u), None) => u,
            _ => c,
        }
    }
    a.chars().count() == b.chars().count() && a.chars().zip(b.chars()).all(|(x, y)| x == y || upper(x) == upper(y))
}

/// Whether the option is on: every checked value is there and points at this executable.
pub fn is_registered(registry: &dyn Registry, entry: &Entry) -> bool {
    entry.checks.iter().all(|c| registry.get_string(&c.path, c.name).is_some_and(|v| eq_ordinal_ignore_case(&v, &c.data)))
}

/// Turns an option on or off. Its keys are always deleted first, so turning it on also replaces entries that
/// point at another executable (`Unregister...` then `Register...`). Stops at the first error, as the C# app's
/// `try` block does. Returns whether the caller should tell the shell that associations changed.
pub fn set_registered(registry: &mut dyn Registry, entry: &Entry, on: bool) -> std::io::Result<bool> {
    for key in &entry.keys {
        registry.delete_tree(key)?;
    }
    if !on {
        return Ok(false);
    }
    for v in &entry.values {
        registry.set_string(&v.path, v.name, &v.data)?;
    }
    Ok(entry.notify_associations)
}

/// The Send To shortcut: `ShareX.lnk` in the Send To folder (`ShortcutHelpers.GetShortcutPath`).
pub fn send_to_shortcut(send_to_folder: &Path) -> PathBuf {
    send_to_folder.join("ShareX.lnk")
}

/// `ShortcutHelpers.CheckShortcut`: the shortcut's target is this executable.
pub fn shortcut_points_at(target: Option<&str>, exe: &Path) -> bool {
    let exe = exe.to_string_lossy();
    !exe.is_empty() && target.is_some_and(|t| !t.is_empty() && eq_ordinal_ignore_case(t, &exe))
}

/// The menu text of a context menu option, in the current language (`IntegrationHelpers.ShellExt*Desc`).
pub fn shell_menu_description(menu: ShellMenu) -> String {
    tr(match menu {
        ShellMenu::Upload => m::IntegrationHelpers_UploadWithShareX,
        ShellMenu::ImageEditor => m::IntegrationHelpers_EditWithShareX,
        ShellMenu::PhotoEditor => m::IntegrationHelpers_EditWithShareXPhotoEditor,
    })
    .to_string()
}

/// `IntegrationHelpers.Check*ShellContextMenuButton`. False where the system has no registry.
pub fn shell_menu_enabled(menu: ShellMenu) -> bool {
    let Some(app) = AppLocation::current() else { return false };
    let entry = shell_menu_entry(menu, &app, &shell_menu_description(menu));
    sys::with_registry(|registry| is_registered(registry, &entry)).unwrap_or(false)
}

/// `IntegrationHelpers.Create*ShellContextMenuButton`: errors are logged, as the C# app writes them to the debug log.
pub fn set_shell_menu(menu: ShellMenu, on: bool) {
    let Some(app) = AppLocation::current() else { return };
    let entry = shell_menu_entry(menu, &app, &shell_menu_description(menu));
    apply(&entry, on, &format!("{menu:?} context menu"));
}

fn apply(entry: &Entry, on: bool, what: &str) {
    match sys::with_registry(|registry| set_registered(registry, entry, on)) {
        Some(Ok(true)) => sys::notify_associations_changed(),
        Some(Ok(false)) | None => {}
        Some(Err(e)) => log::error!("{what}: {e}"),
    }
}

/// `IntegrationHelpers.CheckSendToMenuButton`.
pub fn send_to_enabled() -> bool {
    // The shortcut starts the launcher and not the copy of the program in a slot.
    let (Some(folder), Some(exe)) = (sys::send_to_folder(), sharex_core::paths::effective_executable_path()) else { return false };
    let shortcut = send_to_shortcut(&folder);
    if !shortcut.is_file() {
        return false;
    }
    let target = sys::shortcut_target(&shortcut);
    // The shell gives the target in long form; this copy may run from a folder written in its 8.3 short form.
    shortcut_points_at(target.as_deref(), &exe)
        || target.is_some_and(|t| shortcut_points_at(Some(&sys::long_path(Path::new(&t)).to_string_lossy()), &sys::long_path(&exe)))
}

/// `IntegrationHelpers.CreateSendToMenuButton` (`ShortcutHelpers.SetShortcut`): creates the shortcut, replacing an
/// old one, or deletes it. Returns the error to show, as `SetShortcut` shows it in a message box.
pub fn set_send_to(on: bool) -> Result<(), String> {
    let Some(folder) = sys::send_to_folder() else { return Err(tr(m::IntegrationHelpers_SendToFolderNotFound).into()) };
    let shortcut = send_to_shortcut(&folder);
    let result = if on {
        match sharex_core::paths::effective_executable_path() {
            // `CreateShortcut` does nothing when the target does not exist.
            Some(exe) if exe.is_file() => {
                remove_file_if_present(&shortcut).map_err(|e| e.to_string()).and_then(|()| sys::create_shortcut(&shortcut, &exe, ""))
            }
            _ => Ok(()),
        }
    } else {
        remove_file_if_present(&shortcut).map_err(|e| e.to_string())
    };
    if let Err(e) = &result {
        log::error!("Send to shortcut {}: {e}", shortcut.display());
    }
    result
}

fn remove_file_if_present(path: &Path) -> std::io::Result<()> {
    if path.is_file() { std::fs::remove_file(path) } else { Ok(()) }
}

/// The browsers whose ShareX extension sends pages, links, images and text to ShareX through the native messaging
/// host (`IntegrationHelpers.*ChromeExtensionSupport`, `*FirefoxAddonSupport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Firefox,
}

impl Browser {
    /// The key whose default value is the manifest's path (`ChromeNativeMessagingHosts`, `FirefoxNativeMessagingHosts`).
    pub fn registry_key(self) -> &'static str {
        match self {
            Browser::Chrome => r"SOFTWARE\Google\Chrome\NativeMessagingHosts\com.getsharex.sharex",
            Browser::Firefox => r"SOFTWARE\Mozilla\NativeMessagingHosts\ShareX",
        }
    }

    /// The manifest the build puts next to the executables (`crates/sharex-native-messaging-host/assets`).
    pub fn manifest_file_name(self) -> &'static str {
        match self {
            Browser::Chrome => "host-manifest-chrome.json",
            Browser::Firefox => "host-manifest-firefox.json",
        }
    }

    /// The extension's store page (`OpenChromeExtensionPage`, `OpenFirefoxAddonPage`).
    pub fn store_url(self) -> &'static str {
        match self {
            Browser::Chrome => "https://chrome.google.com/webstore/detail/sharex/nlkoigbdolhchiicbonbihbphgamnaoc",
            Browser::Firefox => "https://addons.mozilla.org/en-US/firefox/addon/sharex/",
        }
    }

    /// `FileHelpers.GetAbsolutePath(manifest)`: the manifest in the executable's folder.
    pub fn manifest_path(self, exe: &Path) -> PathBuf {
        // Split on either separator, as `AppLocation::new` does, so the Windows values are the same in tests elsewhere.
        let exe = exe.to_string_lossy();
        let folder = exe.rfind(['\\', '/']).map_or("", |i| &exe[..=i]);
        PathBuf::from(format!("{folder}{}", self.manifest_file_name()))
    }
}

/// What registering the host for a browser writes: the manifest's path as the key's default value. The check is the
/// same value (`CheckStringValue`); the manifest must also exist, which [`browser_enabled`] checks.
pub fn browser_entry(browser: Browser, manifest: &Path) -> Entry {
    let key = browser.registry_key();
    let value = Value::default(key, manifest.to_string_lossy());
    Entry { values: vec![value.clone()], keys: vec![key.into()], checks: vec![value], notify_associations: false }
}

/// `CheckChromeExtensionSupport`, `CheckFirefoxAddonSupport`: the key points at this executable's manifest, and the
/// manifest is there. False where the system has no registry.
pub fn browser_enabled(browser: Browser) -> bool {
    if let Some(layout) = sys::NATIVE_MESSAGING {
        return native_messaging::enabled(layout, browser);
    }
    // The manifest is next to the launcher, so that the path of it does not change with the slot.
    let Some(exe) = sharex_core::paths::effective_executable_path() else { return false };
    let manifest = browser.manifest_path(&exe);
    let entry = browser_entry(browser, &manifest);
    sys::with_registry(|registry| is_registered(registry, &entry)).unwrap_or(false) && manifest.is_file()
}

/// After turning on failed: whether something was registered anyway, so the box stays on for unticking to remove it.
/// On macOS and Linux any manifest that starts this host counts (D074); Windows doesn't return errors to the page.
pub fn browser_partly_enabled(browser: Browser) -> bool {
    match sys::NATIVE_MESSAGING {
        Some(layout) => native_messaging::partly_enabled(layout, browser),
        None => browser_enabled(browser),
    }
}

/// `CreateChromeExtensionSupport`, `CreateFirefoxAddonSupport`: removes the key, then writes it again when turning on.
/// On Windows errors are only logged, as the C# app writes them to the debug log; on macOS and Linux, which write
/// manifest files instead (D074), the error is returned for the page to show.
pub fn set_browser(browser: Browser, on: bool) -> Result<(), String> {
    if let Some(layout) = sys::NATIVE_MESSAGING {
        return native_messaging::set(layout, browser, on);
    }
    let Some(exe) = sharex_core::paths::effective_executable_path() else { return Ok(()) };
    apply(&browser_entry(browser, &browser.manifest_path(&exe)), on, &format!("{browser:?} native messaging host"));
    Ok(())
}

/// Whether this system has the Chrome extension and Firefox addon cards: Windows through the registry, macOS and
/// Linux through manifest files.
pub fn browsers_available() -> bool {
    sys::AVAILABLE || sys::NATIVE_MESSAGING.is_some()
}

#[cfg_attr(windows, allow(dead_code))]
pub mod native_messaging;

/// The Linux file manager entries (#399): "Upload with ShareX" and "Edit with ShareX Image editor" in the context
/// menus of Dolphin, Nemo, Nautilus, Thunar and Caja. The files are written by `sys::shell::file_manager`; this is the
/// glue to the page, with the user's folders and the executable as parameters so it is tested under a temp folder.
#[cfg(not(windows))]
pub mod file_manager {
    use crate::sys::shell::file_manager::{self as fm, Action, Homes, Labels};
    use sharex_l10n::{main as m, tr};
    use std::path::Path;

    /// The menu texts in the current language (the same as the Windows entries).
    pub fn labels() -> Labels {
        Labels { upload: tr(m::IntegrationHelpers_UploadWithShareX).to_string(), edit_image: tr(m::IntegrationHelpers_EditWithShareX).to_string() }
    }

    /// `~/.local/share` (`XDG_DATA_HOME`) and `~/.config` (`XDG_CONFIG_HOME`).
    fn homes() -> Option<Homes> {
        Some(Homes { data: dirs::data_dir()?, config: dirs::config_dir()? })
    }

    pub fn enabled_in(homes: &Homes, exe: &Path, action: Action) -> bool {
        fm::is_on(homes, exe, action)
    }

    pub fn set_in(homes: &Homes, exe: &Path, action: Action, on: bool, detect: &fm::Detect) -> Result<(), String> {
        fm::set(homes, exe, &labels(), action, on, detect)
    }

    /// The executable the entries start: this copy's AppImage file when it runs from one (the mounted executable of an
    /// AppImage is gone when it exits), else the running one ([`crate::sys::startup::own_launch_path`]). In a Flatpak
    /// sandbox there is nothing to write (the file managers are outside).
    pub fn resolve_exe(appimage: Option<std::ffi::OsString>, appdir: Option<std::ffi::OsString>, flatpak: bool, current: std::io::Result<std::path::PathBuf>) -> Result<std::path::PathBuf, String> {
        if flatpak {
            return Err(tr(m::IntegrationHelpers_FileManagerFlatpak).into());
        }
        crate::sys::startup::own_launch_path(appimage, appdir, current).map_err(|e| e.to_string())
    }

    fn current_exe() -> Result<std::path::PathBuf, String> {
        let (appimage, appdir) = crate::sys::startup::appimage_variables();
        // An AppImage is the program itself: the file it was started from is the path that does not change. The
        // launcher is not used there: under the mount of an AppImage it is a path that is gone when the program
        // exits, and an entry that points at it is broken at the next start.
        let own = match std::env::current_exe() {
            Ok(exe) => crate::sys::startup::own_appimage(appimage.clone(), appdir.clone(), &exe),
            Err(_) => None,
        };
        if let Some(appimage) = own {
            return Ok(appimage);
        }
        // The entry starts the launcher and not the copy of the program in a slot.
        if let Some(launcher) = sharex_core::paths::launcher_path() {
            return Ok(launcher);
        }
        resolve_exe(appimage, appdir, std::env::var_os("FLATPAK_ID").is_some(), std::env::current_exe())
    }

    /// Whether the option is on for this executable.
    pub fn enabled(action: Action) -> bool {
        let (Some(homes), Ok(exe)) = (homes(), current_exe()) else { return false };
        enabled_in(&homes, &exe, action)
    }

    /// Turns the option on or off; the error is shown to the user. Turning off in a Flatpak sandbox does nothing.
    pub fn set(action: Action, on: bool) -> Result<(), String> {
        let Some(homes) = homes() else { return Err(tr(m::IntegrationHelpers_DataFolderNotFound).into()) };
        let exe = match current_exe() {
            Ok(exe) => exe,
            Err(_) if !on => return Ok(()),
            Err(e) => return Err(e),
        };
        let result = set_in(&homes, &exe, action, on, &fm::Detect::system());
        if let Err(e) = &result {
            log::error!("File manager entry {action:?}: {e}");
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_page_glue_installs_with_the_localized_labels_and_reads_the_status_back() {
            let data = std::env::temp_dir().join(format!("sharex page glue {}", std::process::id()));
            let _ = std::fs::remove_dir_all(&data);
            std::fs::create_dir_all(data.join("nautilus")).unwrap();
            let homes = Homes { data: data.clone(), config: data.join("config") };
            let exe = Path::new("/opt/Share X/sharex");
            assert!(!enabled_in(&homes, exe, Action::EditImage));
            let bin = data.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("nautilus"), "").unwrap();
            let detect = fm::Detect { path_dirs: vec![bin], application_dirs: Vec::new() };
            set_in(&homes, exe, Action::EditImage, true, &detect).unwrap();
            assert!(enabled_in(&homes, exe, Action::EditImage) && !enabled_in(&homes, exe, Action::Upload));
            assert!(data.join("nautilus/scripts").join(labels().edit_image).is_file());
            set_in(&homes, exe, Action::EditImage, false, &detect).unwrap();
            assert!(!enabled_in(&homes, exe, Action::EditImage));
            let _ = std::fs::remove_dir_all(&data);
        }

        #[test]
        fn an_inherited_appimage_is_not_started_and_a_flatpak_gets_nothing() {
            let current = || Ok(std::path::PathBuf::from("/opt/ShareX/sharex"));
            // `sys::startup` tests the decision itself; here another program's variables, as inherited.
            let other = || (Some("/home/me/Other.AppImage".into()), Some("/tmp/.mount_Other".into()));
            let (appimage, appdir) = other();
            assert_eq!(resolve_exe(appimage, appdir, false, current()).unwrap(), Path::new("/opt/ShareX/sharex"));
            let (appimage, appdir) = other();
            assert!(resolve_exe(appimage, appdir, true, current()).unwrap_err().contains("Flatpak"));
        }
    }
}

/// The file types registered at startup: `.sxcu` and `.sxie`, as `RegisterMissingExtensions` does.
const STARTUP_FILE_TYPES: [FileType; 2] = [FileType::CustomUploader, FileType::ImageEffect];

/// Whether startup registers the file types: not in portable mode, as in the C# app, and not in sandbox mode or
/// in debug builds (D006), which would take the file types over from an installed ShareX.
fn registers_file_types_at_startup(portable: bool, sandbox: bool, debug_build: bool) -> bool {
    !portable && !sandbox && !debug_build
}

/// `FileTypeRegistration.RegisterMissingExtensions`: at startup, registers the file types that do not already open
/// with this executable.
pub fn register_missing_file_types(portable: bool, sandbox: bool) {
    if !sys::AVAILABLE || !registers_file_types_at_startup(portable, sandbox, cfg!(debug_assertions)) {
        return;
    }
    let Some(app) = AppLocation::current() else { return };
    for file_type in STARTUP_FILE_TYPES {
        let entry = file_type_entry(file_type, &app);
        if !sys::with_registry(|registry| is_registered(registry, &entry)).unwrap_or(true) {
            apply(&entry, true, &format!("{file_type:?} file type"));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A registry in memory: keys by lowercase path (the registry ignores case), each with its values.
    #[derive(Default)]
    pub(crate) struct MemoryRegistry {
        pub keys: BTreeMap<String, BTreeMap<String, String>>,
    }

    impl Registry for MemoryRegistry {
        fn get_string(&self, path: &str, name: Option<&str>) -> Option<String> {
            self.keys.get(&path.to_lowercase())?.get(&name.unwrap_or("").to_lowercase()).cloned()
        }
        fn set_string(&mut self, path: &str, name: Option<&str>, value: &str) -> std::io::Result<()> {
            // Creating a key creates its parents too.
            let lower = path.to_lowercase();
            let mut prefix = String::new();
            for part in lower.split('\\') {
                if !prefix.is_empty() {
                    prefix.push('\\');
                }
                prefix.push_str(part);
                self.keys.entry(prefix.clone()).or_default();
            }
            self.keys.entry(lower).or_default().insert(name.unwrap_or("").to_lowercase(), value.to_string());
            Ok(())
        }
        fn delete_tree(&mut self, path: &str) -> std::io::Result<()> {
            let lower = path.to_lowercase();
            let below = format!("{lower}\\");
            self.keys.retain(|k, _| *k != lower && !k.starts_with(&below));
            Ok(())
        }
    }

    fn app() -> AppLocation {
        AppLocation::new(Path::new(r"C:\Program Files\ShareX\ShareX.exe"))
    }

    fn written(entry: &Entry) -> Vec<(String, Option<&'static str>, String)> {
        entry.values.iter().map(|v| (v.path.clone(), v.name, v.data.clone())).collect()
    }

    #[test]
    fn app_location_quotes_the_executable_and_puts_the_file_icon_beside_it() {
        let app = app();
        assert_eq!(app.application, r#""C:\Program Files\ShareX\ShareX.exe""#);
        assert_eq!(app.file_icon, r#""C:\Program Files\ShareX\ShareX_File_Icon.ico""#);
    }

    #[test]
    fn upload_entry_writes_the_file_and_folder_verbs_as_the_csharp_app_does() {
        let entry = shell_menu_entry(ShellMenu::Upload, &app(), "Upload with ShareX");
        let exe = r#""C:\Program Files\ShareX\ShareX.exe""#;
        let command = format!(r#"{exe} "%1""#);
        assert_eq!(
            written(&entry),
            vec![
                (r"Software\Classes\*\shell\ShareX".into(), None, "Upload with ShareX".into()),
                (r"Software\Classes\*\shell\ShareX".into(), Some("Icon"), format!("{exe},0")),
                (r"Software\Classes\*\shell\ShareX\command".into(), None, command.clone()),
                (r"Software\Classes\Directory\shell\ShareX".into(), None, "Upload with ShareX".into()),
                (r"Software\Classes\Directory\shell\ShareX".into(), Some("Icon"), format!("{exe},0")),
                (r"Software\Classes\Directory\shell\ShareX\command".into(), None, command),
            ]
        );
        assert_eq!(entry.keys, vec![r"Software\Classes\*\shell\ShareX".to_string(), r"Software\Classes\Directory\shell\ShareX".to_string()]);
        assert!(!entry.notify_associations);
    }

    #[test]
    fn editor_entries_write_the_image_verbs_with_their_switches() {
        let exe = r#""C:\Program Files\ShareX\ShareX.exe""#;
        let image = shell_menu_entry(ShellMenu::ImageEditor, &app(), "Edit with ShareX Image editor");
        assert_eq!(
            written(&image),
            vec![
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor".into(), None, "Edit with ShareX Image editor".into()),
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor".into(), Some("Icon"), format!("{exe},0")),
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor\command".into(), None, format!(r#"{exe} -ImageEditor "%1""#)),
            ]
        );
        assert_eq!(image.keys, vec![r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor".to_string()]);

        let photo = shell_menu_entry(ShellMenu::PhotoEditor, &app(), "Edit with ShareX Photo editor");
        assert_eq!(
            written(&photo),
            vec![
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXPhotoEditor".into(), None, "Edit with ShareX Photo editor".into()),
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXPhotoEditor".into(), Some("Icon"), format!("{exe},0")),
                (r"Software\Classes\SystemFileAssociations\image\shell\ShareXPhotoEditor\command".into(), None, format!(r#"{exe} -PhotoEditor "%1""#)),
            ]
        );
        assert_eq!(photo.keys, vec![r"Software\Classes\SystemFileAssociations\image\shell\ShareXPhotoEditor".to_string()]);
    }

    #[test]
    fn file_type_entries_write_the_class_icon_and_open_command() {
        let exe = r#""C:\Program Files\ShareX\ShareX.exe""#;
        let icon = r#""C:\Program Files\ShareX\ShareX_File_Icon.ico""#;
        let sxcu = file_type_entry(FileType::CustomUploader, &app());
        assert_eq!(
            written(&sxcu),
            vec![
                (r"Software\Classes\.sxcu".into(), None, "ShareX.sxcu".into()),
                (r"Software\Classes\ShareX.sxcu".into(), None, "ShareX custom uploader".into()),
                (r"Software\Classes\ShareX.sxcu\DefaultIcon".into(), None, icon.into()),
                (r"Software\Classes\ShareX.sxcu\shell\open\command".into(), None, format!(r#"{exe} -CustomUploader "%1""#)),
            ]
        );
        assert_eq!(sxcu.keys, vec![r"Software\Classes\.sxcu".to_string(), r"Software\Classes\ShareX.sxcu".to_string()]);
        assert!(sxcu.notify_associations);

        let sxie = file_type_entry(FileType::ImageEffect, &app());
        assert_eq!(
            written(&sxie),
            vec![
                (r"Software\Classes\.sxie".into(), None, "ShareX.sxie".into()),
                (r"Software\Classes\ShareX.sxie".into(), None, "ShareX image effect".into()),
                (r"Software\Classes\ShareX.sxie\DefaultIcon".into(), None, icon.into()),
                (r"Software\Classes\ShareX.sxie\shell\open\command".into(), None, format!(r#"{exe} -ImageEffect "%1""#)),
            ]
        );
        assert_eq!(sxie.keys, vec![r"Software\Classes\.sxie".to_string(), r"Software\Classes\ShareX.sxie".to_string()]);
    }

    #[test]
    fn turning_an_option_on_and_off_leaves_nothing_behind() {
        let mut registry = MemoryRegistry::default();
        for entry in [
            shell_menu_entry(ShellMenu::Upload, &app(), "Upload with ShareX"),
            shell_menu_entry(ShellMenu::ImageEditor, &app(), "Edit"),
            shell_menu_entry(ShellMenu::PhotoEditor, &app(), "Photo"),
            file_type_entry(FileType::CustomUploader, &app()),
            file_type_entry(FileType::ImageEffect, &app()),
        ] {
            assert!(!is_registered(&registry, &entry));
            assert_eq!(set_registered(&mut registry, &entry, true).unwrap(), entry.notify_associations);
            assert!(is_registered(&registry, &entry));
            assert!(!set_registered(&mut registry, &entry, false).unwrap());
            assert!(!is_registered(&registry, &entry));
            for key in &entry.keys {
                let lower = key.to_lowercase();
                assert!(!registry.keys.keys().any(|k| *k == lower || k.starts_with(&format!("{lower}\\"))), "{key} left behind");
            }
        }
    }

    #[test]
    fn an_entry_for_another_executable_reads_as_off_and_is_replaced_when_turned_on() {
        let mut registry = MemoryRegistry::default();
        let old = shell_menu_entry(ShellMenu::Upload, &AppLocation::new(Path::new(r"D:\Old\ShareX.exe")), "Upload with ShareX");
        set_registered(&mut registry, &old, true).unwrap();
        // Something else the user put under the key goes with it, as `DeleteSubKeyTree` removes it.
        registry.set_string(r"Software\Classes\*\shell\ShareX\extra", None, "x").unwrap();

        let current = shell_menu_entry(ShellMenu::Upload, &app(), "Upload with ShareX");
        assert!(!is_registered(&registry, &current));
        set_registered(&mut registry, &current, true).unwrap();
        assert!(is_registered(&registry, &current));
        assert!(!is_registered(&registry, &old));
        assert_eq!(registry.get_string(r"Software\Classes\*\shell\ShareX\extra", None), None);
    }

    #[test]
    fn the_check_ignores_case_and_the_menu_text() {
        let mut registry = MemoryRegistry::default();
        let entry = shell_menu_entry(ShellMenu::ImageEditor, &app(), "Edit with ShareX Image editor");
        set_registered(&mut registry, &entry, true).unwrap();
        let key = r"Software\Classes\SystemFileAssociations\image\shell\ShareXImageEditor";
        registry.set_string(&format!(r"{key}\command"), None, r#""c:\PROGRAM FILES\sharex\sharex.EXE" -imageeditor "%1""#).unwrap();
        // The menu text in another language does not matter: only the command is checked.
        assert!(is_registered(&registry, &shell_menu_entry(ShellMenu::ImageEditor, &app(), "Mit ShareX bearbeiten")));
    }

    #[test]
    fn upload_is_on_only_when_both_the_file_and_folder_verbs_are_there() {
        let mut registry = MemoryRegistry::default();
        let entry = shell_menu_entry(ShellMenu::Upload, &app(), "Upload with ShareX");
        set_registered(&mut registry, &entry, true).unwrap();
        registry.delete_tree(r"Software\Classes\Directory\shell\ShareX").unwrap();
        assert!(!is_registered(&registry, &entry));
    }

    #[test]
    fn a_file_type_is_on_only_when_the_extension_points_at_the_class_and_the_command_at_this_executable() {
        let mut registry = MemoryRegistry::default();
        let entry = file_type_entry(FileType::CustomUploader, &app());
        set_registered(&mut registry, &entry, true).unwrap();
        registry.set_string(r"Software\Classes\.sxcu", None, "Other.sxcu").unwrap();
        assert!(!is_registered(&registry, &entry));
    }

    /// Splits a registered command as Windows does for these simple lines (quoted parts, no escapes), with `%1`
    /// replaced by `file`, and drops the executable.
    fn arguments(command: &str, file: &Path) -> Vec<String> {
        let line = command.replace("%1", &file.display().to_string());
        let mut args = Vec::new();
        let (mut current, mut quoted, mut any) = (String::new(), false, false);
        for c in line.chars() {
            match c {
                '"' => (quoted, any) = (!quoted, true),
                ' ' if !quoted => {
                    if any || !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                    any = false;
                }
                c => current.push(c),
            }
        }
        if any || !current.is_empty() {
            args.push(current);
        }
        args.remove(0);
        args
    }

    #[test]
    fn the_registered_command_lines_parse_as_the_jobs_they_name() {
        use crate::{positional_upload, CliCommand, CliUpload, StartOptions};
        let dir = std::env::temp_dir().join(format!("sharex integration args {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("shot one.png");
        let uploader = dir.join("my uploader.sxcu");
        let effect = dir.join("my effect.sxie");
        for f in [&image, &uploader, &effect] {
            std::fs::write(f, b"x").unwrap();
        }
        let command = |entry: Entry| entry.checks.last().unwrap().data.clone();
        let app = app();

        // "Upload with ShareX" on a file and on a folder: the path alone, which ShareX uploads.
        let upload = command(shell_menu_entry(ShellMenu::Upload, &app, "Upload"));
        let uploads = |args: Vec<String>| {
            let opts = StartOptions::parse(args);
            opts.commands.iter().filter(|c| !c.is_command).filter_map(|c| positional_upload(&c.command)).collect::<Vec<_>>()
        };
        assert_eq!(uploads(arguments(&upload, &image)), [CliUpload::Path(image.clone())]);
        assert_eq!(uploads(arguments(&upload, &dir)), [CliUpload::Path(dir.clone())]);

        // "-ImageEditor FILE" is caught by the `sharex` binary before `StartOptions` (WF-02, #400); "-PhotoEditor FILE"
        // runs the Photo editor job with the file.
        let photo = StartOptions::parse(arguments(&command(shell_menu_entry(ShellMenu::PhotoEditor, &app, "Photo")), &image));
        assert_eq!(photo.commands, [CliCommand { command: "PhotoEditor".into(), parameter: Some(image.display().to_string()), is_command: true }]);
        let edit = arguments(&command(shell_menu_entry(ShellMenu::ImageEditor, &app, "Edit")), &image);
        assert_eq!(edit, vec!["-ImageEditor".to_string(), image.display().to_string()]);

        // Opening a `.sxcu` or `.sxie` file imports it.
        let sxcu = StartOptions::parse(arguments(&command(file_type_entry(FileType::CustomUploader, &app)), &uploader));
        assert_eq!(sxcu.commands, [CliCommand { command: "CustomUploader".into(), parameter: Some(uploader.display().to_string()), is_command: true }]);
        let sxie = StartOptions::parse(arguments(&command(file_type_entry(FileType::ImageEffect, &app)), &effect));
        assert_eq!(sxie.commands, [CliCommand { command: "ImageEffect".into(), parameter: Some(effect.display().to_string()), is_command: true }]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_registers_sxcu_and_sxie_but_not_when_portable_sandboxed_or_a_debug_build() {
        assert_eq!(STARTUP_FILE_TYPES, [FileType::CustomUploader, FileType::ImageEffect]);
        assert!(registers_file_types_at_startup(false, false, false));
        assert!(!registers_file_types_at_startup(true, false, false));
        assert!(!registers_file_types_at_startup(false, true, false));
        assert!(!registers_file_types_at_startup(false, false, true));
    }

    #[test]
    fn ordinal_ignore_case_compares_simple_uppercase_forms() {
        assert!(eq_ordinal_ignore_case(r"C:\Users\Émile\ShareX.exe", r"c:\users\émile\sharex.EXE"));
        assert!(!eq_ordinal_ignore_case("a", "ab"));
        // `ß` has no single uppercase character, so it matches only itself, as in .NET.
        assert!(!eq_ordinal_ignore_case("straße", "STRASSE"));
        assert!(eq_ordinal_ignore_case("straße", "STRAßE"));
    }

    #[test]
    fn the_browser_entries_point_the_csharp_keys_at_the_manifests_beside_the_executable() {
        let exe = Path::new(r"C:\Program Files\ShareX\sharex.exe");
        let chrome = browser_entry(Browser::Chrome, &Browser::Chrome.manifest_path(exe));
        assert_eq!(
            written(&chrome),
            vec![(
                r"SOFTWARE\Google\Chrome\NativeMessagingHosts\com.getsharex.sharex".into(),
                None,
                r"C:\Program Files\ShareX\host-manifest-chrome.json".into()
            )]
        );
        assert_eq!(chrome.keys, vec![r"SOFTWARE\Google\Chrome\NativeMessagingHosts\com.getsharex.sharex".to_string()]);
        let firefox = browser_entry(Browser::Firefox, &Browser::Firefox.manifest_path(exe));
        assert_eq!(
            written(&firefox),
            vec![(r"SOFTWARE\Mozilla\NativeMessagingHosts\ShareX".into(), None, r"C:\Program Files\ShareX\host-manifest-firefox.json".into())]
        );
        assert_eq!(firefox.keys, vec![r"SOFTWARE\Mozilla\NativeMessagingHosts\ShareX".to_string()]);
        assert!(!chrome.notify_associations && !firefox.notify_associations);
        assert_eq!(Browser::Chrome.store_url(), "https://chrome.google.com/webstore/detail/sharex/nlkoigbdolhchiicbonbihbphgamnaoc");
        assert_eq!(Browser::Firefox.store_url(), "https://addons.mozilla.org/en-US/firefox/addon/sharex/");
    }

    #[test]
    fn a_browser_registered_for_another_copy_reads_as_off_and_turning_off_removes_the_key() {
        let mut registry = MemoryRegistry::default();
        let exe = Path::new(r"C:\Program Files\ShareX\sharex.exe");
        let old = browser_entry(Browser::Chrome, Path::new(r"D:\Old ShareX\host-manifest-chrome.json"));
        set_registered(&mut registry, &old, true).unwrap();
        let current = browser_entry(Browser::Chrome, &Browser::Chrome.manifest_path(exe));
        assert!(!is_registered(&registry, &current));
        set_registered(&mut registry, &current, true).unwrap();
        // The path is compared ignoring case, as `CheckStringValue` does.
        registry.set_string(Browser::Chrome.registry_key(), None, r"c:\program files\sharex\HOST-MANIFEST-CHROME.json").unwrap();
        assert!(is_registered(&registry, &current));
        set_registered(&mut registry, &current, false).unwrap();
        assert!(!is_registered(&registry, &current));
        assert!(!registry.keys.contains_key(&Browser::Chrome.registry_key().to_lowercase()));
    }

    /// The manifests the page registers are the ones the host's build copies, which name the host's executable.
    #[test]
    fn the_registered_manifests_are_the_host_crates_assets() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../sharex-native-messaging-host/assets");
        for browser in [Browser::Chrome, Browser::Firefox] {
            let text = std::fs::read_to_string(assets.join(browser.manifest_file_name())).unwrap();
            let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(manifest["path"], "sharex-native-messaging-host.exe", "{browser:?}");
        }
    }

    #[test]
    fn send_to_shortcut_is_sharex_lnk_and_must_point_at_this_executable() {
        let folder = Path::new(r"C:\Users\me\AppData\Roaming\Microsoft\Windows\SendTo");
        assert_eq!(send_to_shortcut(folder), folder.join("ShareX.lnk"));
        let exe = Path::new(r"C:\Program Files\ShareX\ShareX.exe");
        assert!(shortcut_points_at(Some(r"c:\program files\sharex\SHAREX.exe"), exe));
        assert!(!shortcut_points_at(Some(r"D:\Old\ShareX.exe"), exe));
        assert!(!shortcut_points_at(Some(""), exe));
        assert!(!shortcut_points_at(None, exe));
    }
}
