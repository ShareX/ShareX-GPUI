//! The open-file and folder picker ([`crate::open_dialog`]): the system's `IFileOpenDialog`, set up as Avalonia's
//! `Win32StorageProvider.ShowFilePickerAsync` sets it up, shown on a thread of its own as GPUI shows its dialogs so the
//! UI thread keeps running. It is owned by the active window, as GPUI's picker is, and closes when its receiver is
//! dropped or its owner goes away, as GPUI's does.

use crate::open_dialog::{OpenOptions, OpenReceiver};
use super::windows_save::Apartment;
use std::cell::RefCell;
use std::path::PathBuf;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT,
    FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOTESTFILECREATE, FOS_NOVALIDATE, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};

type Sender = futures_channel::oneshot::Sender<anyhow::Result<Option<Vec<PathBuf>>>>;

pub(crate) fn prompt_for_paths(options: OpenOptions) -> OpenReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    // GPUI's picker is owned by its active window (`find_current_active_window`): this thread's active window.
    let owner = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() } as isize;
    let spawned = std::thread::Builder::new().name("open-dialog".into()).spawn(move || {
        WATCH.with(|watch| *watch.borrow_mut() = Some(Watch { dialog: None, sender, owner }));
        let result = Apartment::new().map_err(anyhow::Error::from).and_then(|_apartment| show(&options, owner));
        if let Some(watch) = WATCH.with(|watch| watch.borrow_mut().take()) {
            let _ = watch.sender.send(result);
        }
    });
    if let Err(e) = spawned {
        log::error!("cannot start the open dialog: {e}");
    }
    receiver
}

/// The options Avalonia adds to the dialog's own (`DefaultDialogOptions`), and the picker's kind.
fn dialog_options(base: FILEOPENDIALOGOPTIONS, folders: bool, multiple: bool) -> FILEOPENDIALOGOPTIONS {
    let mut options = base | FOS_FORCEFILESYSTEM | FOS_NOVALIDATE | FOS_PATHMUSTEXIST | FOS_NOTESTFILECREATE | FOS_DONTADDTORECENT;
    if folders {
        options |= FOS_PICKFOLDERS;
    }
    if multiple {
        options |= FOS_ALLOWMULTISELECT;
    }
    options
}

/// The dialog thread's picker: who gets the result, the window that owns it and, while it is shown, the dialog.
struct Watch {
    dialog: Option<IFileOpenDialog>,
    sender: Sender,
    owner: isize,
}

thread_local! {
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

/// Whether the receiver has been dropped or the owner window is gone, so nobody waits for the picker any more. A hidden
/// owner still counts: the tray menu, which owns the pickers its items open, hides as soon as it is clicked.
fn abandoned() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    WATCH.with(|watch| {
        watch
            .borrow()
            .as_ref()
            .is_none_or(|watch| watch.sender.is_canceled() || (watch.owner != 0 && unsafe { IsWindow(watch.owner as _) } == 0))
    })
}

/// Every 100 ms while the dialog is open (GPUI's `CancellationTimer`): closes it, as cancelled, once it is
/// [`abandoned`]. As GPUI does (`close_dialog`), it closes every dialog window on this thread, so a message box the
/// picker has opened over itself goes first; `IFileDialog::Close` called from a timer leaves the picker open.
unsafe extern "system" fn check_abandoned(_: windows_sys::Win32::Foundation::HWND, _: u32, _: usize, _: u32) {
    use windows::core::Interface;
    use windows::Win32::System::Ole::IOleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowThreadProcessId};
    if !abandoned() {
        return;
    }
    let dialog = WATCH.with(|watch| watch.borrow().as_ref().and_then(|watch| watch.dialog.clone()));
    let Some(window) = dialog.and_then(|d| d.cast::<IOleWindow>().ok()).and_then(|w| unsafe { w.GetWindow() }.ok()) else { return };
    let thread = unsafe { GetWindowThreadProcessId(window.0 as _, std::ptr::null_mut()) };
    if thread != 0 {
        unsafe { EnumThreadWindows(thread, Some(close_dialog_window), 0) };
    }
}

/// Posts `WM_CLOSE` (Cancel) to a dialog window (`#32770`), leaving the thread's other windows alone.
unsafe extern "system" fn close_dialog_window(hwnd: windows_sys::Win32::Foundation::HWND, _: isize) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, PostMessageW, WM_CLOSE};
    let mut class = [0u16; 16];
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) } as usize;
    if class.get(..length) == Some("#32770".encode_utf16().collect::<Vec<_>>().as_slice()) {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    }
    1
}

/// A thread timer that runs [`check_abandoned`] in the dialog's message loop, stopped when dropped.
struct Timer(usize);

impl Timer {
    fn new() -> Self {
        Self(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetTimer(std::ptr::null_mut(), 0, 100, Some(check_abandoned)) })
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(std::ptr::null_mut(), self.0) };
        }
    }
}

fn set_dialog(dialog: Option<IFileOpenDialog>) {
    WATCH.with(|watch| {
        if let Some(watch) = watch.borrow_mut().as_mut() {
            watch.dialog = dialog;
        }
    });
}

fn show(options: &OpenOptions, owner: isize) -> anyhow::Result<Option<Vec<PathBuf>>> {
    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)? };
    unsafe {
        dialog.SetOptions(dialog_options(dialog.GetOptions()?, options.folders, options.multiple))?;
        // Avalonia sets the title even without one (an empty one, which leaves the system's).
        dialog.SetTitle(&HSTRING::from(options.title.as_deref().unwrap_or_default()))?;
    }
    let types = options.dialog_types();
    if !types.is_empty() {
        // The strings stay alive until `SetFileTypes` has copied them.
        let names: Vec<HSTRING> = types.iter().map(|t| HSTRING::from(t.name.as_str())).collect();
        let patterns: Vec<HSTRING> = types.iter().map(|t| HSTRING::from(t.pattern())).collect();
        let specs: Vec<COMDLG_FILTERSPEC> =
            names.iter().zip(&patterns).map(|(n, p)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) }).collect();
        unsafe {
            dialog.SetFileTypes(&specs)?;
            dialog.SetFileTypeIndex(1)?;
        }
    }
    if let Some(item) = options.existing_start_folder().and_then(super::windows_save::folder_item) {
        unsafe {
            let _ = dialog.SetFolder(&item);
            let _ = dialog.SetDefaultFolder(&item);
        }
    }
    if abandoned() {
        return Ok(None);
    }
    // The timer closes the dialog through this reference; it is let go before COM is (the apartment outlives `show`).
    set_dialog(Some(dialog.clone()));
    let shown = {
        let _timer = Timer::new();
        unsafe { dialog.Show(Some(HWND(owner as *mut _))) }
    };
    set_dialog(None);
    match shown {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(None),
        Err(e) => Err(e.into()),
        Ok(()) => results(&dialog, options.multiple),
    }
}

/// The chosen paths (`Results` for a multiple choice, `Result` otherwise, as Avalonia reads them); `None` for none.
fn results(dialog: &IFileOpenDialog, multiple: bool) -> anyhow::Result<Option<Vec<PathBuf>>> {
    let mut paths = Vec::new();
    unsafe {
        if multiple {
            let items = dialog.GetResults()?;
            for i in 0..items.GetCount()? {
                paths.push(path_of(&items.GetItemAt(i)?)?);
            }
        } else {
            paths.push(path_of(&dialog.GetResult()?)?);
        }
    }
    Ok((!paths.is_empty()).then_some(paths))
}

fn path_of(item: &IShellItem) -> anyhow::Result<PathBuf> {
    unsafe {
        let text: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = text.to_string();
        CoTaskMemFree(Some(text.0 as _));
        Ok(PathBuf::from(path?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{FOS_FILEMUSTEXIST, FOS_NOCHANGEDIR};

    #[test]
    fn the_options_are_avalonias() {
        let base = FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
        let avalonia = FOS_FORCEFILESYSTEM | FOS_NOVALIDATE | FOS_PATHMUSTEXIST | FOS_NOTESTFILECREATE | FOS_DONTADDTORECENT;
        assert_eq!(dialog_options(base, false, false), base | avalonia);
        assert_eq!(dialog_options(base, true, false), base | avalonia | FOS_PICKFOLDERS);
        assert_eq!(dialog_options(base, false, true), base | avalonia | FOS_ALLOWMULTISELECT);
    }
}
