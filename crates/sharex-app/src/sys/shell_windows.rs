//! Windows shell integration: the current user's registry hive (`RegistryHelpers` on `HKEY_CURRENT_USER`), the Send
//! To folder and its shortcut (`ShortcutHelpers`, through `IShellLinkW` instead of WSH), and the shell's association
//! change notice.

use super::windows::{from_wide, wide};
use crate::integration::Registry;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_SendTo, IShellLinkW, SHChangeNotify, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_FLUSH,
};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};

/// The options exist on Windows.
pub const AVAILABLE: bool = true;

/// The native messaging host is registered in the registry, not with manifest files.
pub const NATIVE_MESSAGING: Option<crate::integration::native_messaging::Layout> = None;

fn check(status: WIN32_ERROR) -> std::io::Result<()> {
    if status == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(status as i32)) }
}

/// `HKEY_CURRENT_USER`, with every path under `prefix` (empty for the real keys; the tests use a throwaway key).
pub struct CurrentUserRegistry {
    prefix: String,
}

impl CurrentUserRegistry {
    pub fn new() -> Self {
        CurrentUserRegistry { prefix: String::new() }
    }

    fn full(&self, path: &str) -> String {
        if self.prefix.is_empty() { path.to_string() } else { format!(r"{}\{path}", self.prefix) }
    }
}

impl Registry for CurrentUserRegistry {
    fn get_string(&self, path: &str, name: Option<&str>) -> Option<String> {
        let path = wide(self.full(path));
        let name = name.map(wide);
        let name_ptr = name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
        // `RegistryKey.GetValue` returns strings, with `REG_EXPAND_SZ` expanded, and nothing for other types.
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
        let mut size = 0u32;
        loop {
            let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
            let mut bytes = (buffer.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(HKEY_CURRENT_USER, path.as_ptr(), name_ptr, flags, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
            };
            match status {
                ERROR_SUCCESS => {
                    let len = (bytes as usize / 2).min(buffer.len());
                    return Some(from_wide(&buffer[..len]));
                }
                ERROR_MORE_DATA if bytes > size => size = bytes,
                _ => return None,
            }
        }
    }

    fn set_string(&mut self, path: &str, name: Option<&str>, value: &str) -> std::io::Result<()> {
        let path = wide(self.full(path));
        let mut key: HKEY = std::ptr::null_mut();
        check(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        })?;
        let name = name.map(wide);
        let data = wide(value);
        let status = unsafe {
            RegSetValueExW(key, name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
        };
        unsafe { RegCloseKey(key) };
        check(status)
    }

    fn delete_tree(&mut self, path: &str) -> std::io::Result<()> {
        let path = wide(self.full(path));
        match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        }
    }
}

/// Runs `f` with the current user's registry.
pub fn with_registry<R>(f: impl FnOnce(&mut dyn Registry) -> R) -> Option<R> {
    Some(f(&mut CurrentUserRegistry::new()))
}

/// `SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH)`, so Explorer shows the new file type icons at once.
pub fn notify_associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH, None, None) };
}

/// The Send To folder (`Environment.SpecialFolder.SendTo`).
pub fn send_to_folder() -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_SendTo, KF_FLAG_DEFAULT, None).ok()?;
        let result = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        result.filter(|p| !p.as_os_str().is_empty())
    }
}

/// Runs `f` with COM initialized on this thread. GPUI has already initialized it on its UI thread, which only adds a
/// reference here; balanced by `CoUninitialize` whenever the call succeeded.
pub(crate) fn with_com<R>(f: impl FnOnce() -> windows::core::Result<R>) -> windows::core::Result<R> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = f();
    if initialized {
        unsafe { CoUninitialize() };
    }
    result
}

/// The long form of `path` (`GetLongPathNameW`), or `path` itself when it can't be found. The shell resolves a
/// shortcut's target to the long path, while ShareX may run from a folder written in its 8.3 short form
/// (`C:\Users\RUNNER~1\...`).
pub fn long_path(path: &Path) -> PathBuf {
    let mut buffer = vec![0u16; 1024];
    let n = unsafe { windows::Win32::Storage::FileSystem::GetLongPathNameW(&HSTRING::from(path.as_os_str()), Some(&mut buffer)) } as usize;
    if n == 0 || n > buffer.len() {
        return path.to_path_buf();
    }
    PathBuf::from(String::from_utf16_lossy(&buffer[..n]))
}

/// The shortcut's target path (`IWshShortcut.TargetPath`), or `None` when it cannot be read.
pub fn shortcut_target(shortcut: &Path) -> Option<String> {
    let result = with_com(|| unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(shortcut.as_os_str()), STGM_READ)?;
        let mut buffer = [0u16; 32768];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0)?;
        Ok(from_wide(&buffer))
    });
    match result {
        Ok(target) => Some(target),
        Err(e) => {
            log::debug!("cannot read the shortcut {}: {e}", shortcut.display());
            None
        }
    }
}

/// `ShortcutHelpers.CreateShortcut`: a shortcut to `target` with `arguments`, starting in the target's folder.
pub fn create_shortcut(shortcut: &Path, target: &Path, arguments: &str) -> Result<(), String> {
    let working_dir = target.parent().map(|p| p.as_os_str().to_owned()).unwrap_or_default();
    with_com(|| unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        link.SetArguments(&HSTRING::from(arguments))?;
        link.SetWorkingDirectory(&HSTRING::from(working_dir.as_os_str()))?;
        link.cast::<IPersistFile>()?.Save(PCWSTR(HSTRING::from(shortcut.as_os_str()).as_ptr()), true)
    })
    .map_err(|e| e.message())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::{browser_entry, file_type_entry, is_registered, Browser, set_registered, shell_menu_entry, AppLocation, FileType, ShellMenu};

    /// A throwaway key of its own directly under `HKEY_CURRENT_USER\Software`, deleted with everything in it when
    /// dropped. There is no shared parent key: the tests run in parallel, here and in other checkouts on the same
    /// machine, and deleting a shared parent while another test was creating its child under it made that create fail
    /// (#573).
    struct Throwaway(CurrentUserRegistry);

    impl Throwaway {
        fn new(test: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            Throwaway(CurrentUserRegistry { prefix: format!(r"Software\ShareX-GPUI-test-{test}-{}-{nanos}", std::process::id()) })
        }
    }

    impl Drop for Throwaway {
        fn drop(&mut self) {
            // `RegDeleteTreeW` with a subkey deletes that key itself too, so nothing is left behind.
            let prefix = std::mem::take(&mut self.0.prefix);
            let _ = CurrentUserRegistry::new().delete_tree(&prefix);
        }
    }

    /// Whether `HKEY_CURRENT_USER\<path>` exists.
    fn key_exists(path: &str) -> bool {
        use windows_sys::Win32::System::Registry::{RegOpenKeyExW, KEY_READ};
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) };
        if status == ERROR_SUCCESS {
            unsafe { RegCloseKey(key) };
        }
        status == ERROR_SUCCESS
    }

    #[test]
    fn a_throwaway_key_is_gone_after_its_test() {
        let mut t = Throwaway::new("cleanup");
        t.0.set_string(r"a\b", Some("x"), "y").unwrap();
        let key = t.0.prefix.clone();
        assert!(key_exists(&key), "{key} was not created");
        drop(t);
        assert!(!key_exists(&key), "{key} left behind");
    }

    #[test]
    fn the_registry_round_trips_strings_and_deletes_trees() {
        let mut t = Throwaway::new("roundtrip");
        let r = &mut t.0;
        assert_eq!(r.get_string(r"a\b", None), None);
        r.set_string(r"a\b", None, "default").unwrap();
        r.set_string(r"a\b", Some("Icon"), "\"C:\\x y\\ShareX.exe\",0").unwrap();
        r.set_string(r"a\b\c", None, &"long ".repeat(400)).unwrap();
        assert_eq!(r.get_string(r"a\b", None).as_deref(), Some("default"));
        assert_eq!(r.get_string(r"A\B", Some("icon")).as_deref(), Some("\"C:\\x y\\ShareX.exe\",0"));
        assert_eq!(r.get_string(r"a\b\c", None), Some("long ".repeat(400)));
        r.delete_tree(r"a\b").unwrap();
        assert_eq!(r.get_string(r"a\b\c", None), None);
        assert_eq!(r.get_string(r"a\b", None), None);
        // Deleting a missing key is not an error.
        r.delete_tree(r"a\b").unwrap();
    }

    #[test]
    fn every_entry_writes_and_removes_cleanly_in_a_throwaway_key() {
        let mut t = Throwaway::new("entries");
        let app = AppLocation::new(Path::new(r"C:\Program Files\ShareX\ShareX.exe"));
        for entry in [
            shell_menu_entry(ShellMenu::Upload, &app, "Upload with ShareX"),
            shell_menu_entry(ShellMenu::ImageEditor, &app, "Edit with ShareX Image editor"),
            shell_menu_entry(ShellMenu::PhotoEditor, &app, "Edit with ShareX Photo editor"),
            file_type_entry(FileType::CustomUploader, &app),
            file_type_entry(FileType::ImageEffect, &app),
            browser_entry(Browser::Chrome, Path::new(r"C:\Program Files\ShareX\host-manifest-chrome.json")),
            browser_entry(Browser::Firefox, Path::new(r"C:\Program Files\ShareX\host-manifest-firefox.json")),
        ] {
            set_registered(&mut t.0, &entry, true).unwrap();
            assert!(is_registered(&t.0, &entry));
            for v in &entry.values {
                assert_eq!(t.0.get_string(&v.path, v.name).as_deref(), Some(v.data.as_str()), "{}", v.path);
            }
            set_registered(&mut t.0, &entry, false).unwrap();
            assert!(!is_registered(&t.0, &entry));
            for key in &entry.keys {
                assert_eq!(t.0.get_string(key, None), None, "{key} left behind");
            }
        }
    }

    #[test]
    fn a_shortcut_is_created_with_the_target_and_read_back() {
        let dir = std::env::temp_dir().join(format!("sharex-shortcut-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = std::env::current_exe().unwrap();
        let shortcut = crate::integration::send_to_shortcut(&dir);
        create_shortcut(&shortcut, &target, "").unwrap();
        let read = shortcut_target(&shortcut);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(crate::integration::shortcut_points_at(read.as_deref(), &target), "{read:?} != {}", target.display());
    }

    #[test]
    fn the_send_to_folder_is_found() {
        let folder = send_to_folder().expect("Send To folder");
        assert!(folder.is_absolute(), "{}", folder.display());
    }
}
