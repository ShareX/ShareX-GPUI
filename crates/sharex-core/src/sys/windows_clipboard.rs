//! `WindowsClipboard.SetImage`: an image on the Windows clipboard as ShareX puts it there, a `CF_DIB`, the `PNG`
//! format and, when given, `HTML Format`, the formats `System.Windows.Forms.Clipboard.SetImage` wrote.

use crate::clipboard::{RETRY_COUNT, RETRY_DELAY};
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

const CF_DIB: u32 = 8;

/// Replaces the clipboard's contents with `dib`, `png` and `html` (UTF-8, with its `CF_HTML` header).
pub fn set_image(dib: &[u8], png: &[u8], html: Option<&str>) -> std::io::Result<()> {
    open()?;
    let result = (|| {
        if unsafe { EmptyClipboard() } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        set_data(CF_DIB, dib)?;
        set_data(register_format("PNG")?, png)?;
        if let Some(html) = html.filter(|h| !h.is_empty()) {
            let mut bytes = html.as_bytes().to_vec();
            bytes.push(0);
            set_data(register_format("HTML Format")?, &bytes)?;
        }
        Ok(())
    })();
    unsafe { CloseClipboard() };
    result
}

fn open() -> std::io::Result<()> {
    for i in 0.. {
        // No owner window: the clipboard keeps the data, as arboard's copies do.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return Ok(());
        }
        if i >= RETRY_COUNT {
            break;
        }
        std::thread::sleep(RETRY_DELAY);
    }
    Err(std::io::Error::last_os_error())
}

fn register_format(name: &str) -> std::io::Result<u32> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    match unsafe { RegisterClipboardFormatW(wide.as_ptr()) } {
        0 => Err(std::io::Error::last_os_error()),
        format => Ok(format),
    }
}

fn set_data(format: u32, data: &[u8]) -> std::io::Result<()> {
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { GlobalFree(handle) };
        return Err(error);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), pointer.cast::<u8>(), data.len());
        GlobalUnlock(handle);
    }
    // The clipboard owns the memory once this succeeds.
    if unsafe { SetClipboardData(format, handle as HANDLE) }.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { GlobalFree(handle) };
        return Err(error);
    }
    Ok(())
}
