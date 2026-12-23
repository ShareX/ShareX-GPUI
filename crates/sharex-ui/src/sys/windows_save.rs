//! The save dialog with file types ([`crate::save_dialog`]): the system's `IFileSaveDialog`, shown on a thread of its
//! own as GPUI shows its dialogs, owned by this process's foreground window so it is modal over it.

use crate::save_dialog::{initial_type, FileType, SaveReceiver};
use std::path::{Path, PathBuf};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileSaveDialog, IFileDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};

pub(crate) fn prompt_for_new_path(directory: &Path, suggested_name: Option<&str>, types: &[FileType], title: Option<&str>) -> SaveReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let directory = directory.to_path_buf();
    let suggested_name = suggested_name.map(str::to_owned);
    let types = types.to_vec();
    let title = title.map(str::to_owned);
    let owner = foreground_window_of_this_process();
    let spawned = std::thread::Builder::new().name("save-dialog".into()).spawn(move || {
        let result = show(&directory, suggested_name.as_deref(), &types, title.as_deref(), owner);
        let _ = sender.send(result);
    });
    if let Err(e) = spawned {
        log::error!("cannot start the save dialog: {e}");
    }
    receiver
}

/// This process's window in the foreground, which the dialog is modal over (GPUI uses its active window).
fn foreground_window_of_this_process() -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !hwnd.is_null() && pid == std::process::id() { hwnd as isize } else { 0 }
    }
}

/// COM for this thread, released when it goes (the open dialog's too, [`super::windows_open`]).
pub(crate) struct Apartment;

impl Apartment {
    pub(crate) fn new() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// A folder as the shell's dialogs take it: a full path with backslashes. Not `canonicalize`, whose `\\?\UNC\` path of
/// a network share (or a drive that is one) the shell can't parse. `None` for a folder that isn't there: the dialog then
/// opens where the system likes.
pub(crate) fn folder_item(folder: &Path) -> Option<IShellItem> {
    let folder = std::path::absolute(folder).ok().filter(|f| f.is_dir())?;
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(folder.as_os_str()), None) }.ok()
}

/// Gives the dialog its file types, starting on `types[start]`.
pub(crate) fn set_file_types(dialog: &IFileDialog, types: &[FileType], start: usize) -> windows::core::Result<()> {
    // The strings stay alive until `SetFileTypes` has copied them.
    let strings: Vec<(HSTRING, HSTRING)> = types.iter().map(|t| (HSTRING::from(t.name.as_str()), HSTRING::from(t.pattern()))).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = strings
        .iter()
        .map(|(name, pattern)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) })
        .collect();
    unsafe {
        dialog.SetFileTypes(&specs)?;
        // 1-based.
        dialog.SetFileTypeIndex(start as u32 + 1)
    }
}

/// The path of the file or folder the user chose.
pub(crate) fn path_of(item: &IShellItem) -> anyhow::Result<PathBuf> {
    unsafe {
        let text = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = text.to_string();
        CoTaskMemFree(Some(text.0 as _));
        Ok(PathBuf::from(path?))
    }
}

fn show(directory: &Path, suggested_name: Option<&str>, types: &[FileType], title: Option<&str>, owner: isize) -> anyhow::Result<Option<PathBuf>> {
    let _apartment = Apartment::new()?;
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)? };
    if let Some(title) = title {
        unsafe { dialog.SetTitle(&HSTRING::from(title))? };
    }
    if let Some(item) = folder_item(directory) {
        let _ = unsafe { dialog.SetFolder(&item) };
    }
    if let Some(name) = suggested_name {
        unsafe { dialog.SetFileName(&HSTRING::from(name))? };
    }
    let start = initial_type(types, suggested_name);
    set_file_types(&dialog, types, start)?;
    unsafe {
        // With a default extension set, a name typed without one gets the chosen type's.
        if let Some(ext) = types.get(start).and_then(FileType::default_extension) {
            dialog.SetDefaultExtension(&HSTRING::from(ext))?;
        }
    }
    if let Err(e) = unsafe { dialog.Show(Some(HWND(owner as *mut _))) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(None);
        }
        return Err(e.into());
    }
    Ok(Some(path_of(&unsafe { dialog.GetResult()? })?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;

    #[test]
    fn the_shell_takes_a_folder() {
        let _apartment = Apartment::new().unwrap();
        let folder = std::env::temp_dir();
        let slashes = folder.to_string_lossy().replace('\\', "/");
        let item = folder_item(Path::new(&slashes)).unwrap();
        let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH).unwrap().to_string().unwrap() };
        assert!(Path::new(&name).is_dir(), "{name}");
        assert!(folder_item(Path::new("")).is_none());
        assert!(folder_item(&folder.join("sharex-no-such-folder")).is_none());
    }
}
