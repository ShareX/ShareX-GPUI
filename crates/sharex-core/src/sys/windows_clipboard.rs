//! Images on the Windows clipboard. Reading one: `ClipboardHelpers.GetImage`, the `PNG` format, else the bitmap.
//!
//! `WindowsClipboard.SetImage`: an image on the Windows clipboard as ShareX puts it there, a `CF_DIB`, the `PNG`
//! format and, when given, `HTML Format`, the formats `System.Windows.Forms.Clipboard.SetImage` wrote.

use crate::clipboard::{RETRY_COUNT, RETRY_DELAY};
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};

const CF_DIB: u32 = 8;
/// Windows makes this one out of a `CF_DIB` or a `CF_BITMAP` when the application gave only those.
const CF_DIBV5: u32 = 17;

/// The clipboard's image: its `PNG` format, or its bitmap when there is no such format or it can't be read.
pub fn image() -> Option<image::RgbaImage> {
    let png = register_format("PNG").ok()?;
    let read = |format| {
        open().ok()?;
        let bytes = data(format);
        // Closed before the picture is decoded: other applications wait for the clipboard.
        unsafe { CloseClipboard() };
        bytes
    };
    read(png)
        .and_then(|bytes| crate::clipboard_read::decode_limited(&bytes))
        .or_else(|| crate::clipboard_dib::decode(read(CF_DIBV5)?, crate::clipboard_read::limits()))
}

/// A format's bytes on the open clipboard; `None` when it isn't there or is larger than an image is read.
fn data(format: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open, and keeps the memory it gives until it is closed; the memory is locked while it is
    // copied, up to its own size.
    unsafe {
        let handle = GetClipboardData(format);
        if handle.is_null() {
            return None;
        }
        let size = GlobalSize(handle);
        if size == 0 || size as u64 > crate::clipboard_read::MAX_BYTES {
            return None;
        }
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec();
        GlobalUnlock(handle);
        Some(bytes)
    }
}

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
