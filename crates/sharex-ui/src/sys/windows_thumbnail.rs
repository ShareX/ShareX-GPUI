//! The shell's thumbnail of a file on Windows (`NativeMethods.GetFileThumbnail`): `IShellItemImageFactory.GetImage`
//! with `SIIGBF_RESIZETOFIT` (and `SIIGBF_THUMBNAILONLY` where no icon is wanted), read back as `WindowsImageInterop.FromHBitmap` reads it, with the alpha dropped.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP,
    HGDIOBJ, ReleaseDC,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY};

/// Keeps the process's multithreaded apartment open, once, so a thread that has joined no apartment can use COM in
/// it. GPUI's background threads are the Windows thread pool's, whose callbacks must not leave a `CoInitializeEx`
/// behind; .NET's thread pool threads, where `Task.Run` makes the C# call, are in the multithreaded apartment too. A
/// thread in a single-threaded apartment keeps it.
fn ensure_mta() {
    static MTA: OnceLock<()> = OnceLock::new();
    MTA.get_or_init(|| {
        // The cookie is never given back: the apartment stays open while the process runs.
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            log::warn!("CoIncrementMTAUsage: {e}");
        }
    });
}

/// Deletes the bitmap the shell made.
struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

pub(super) fn file_thumbnail(path: &Path, width: u32, height: u32, or_icon: bool) -> Option<image::RgbaImage> {
    if width == 0 || height == 0 {
        return None;
    }
    ensure_mta();
    // The shell parses only full paths with backslashes; `GetFullPathNameW` turns forward slashes and a relative path
    // into one, as the file system APIs that found the file read them.
    let full = std::path::absolute(path).ok()?;
    let wide: Vec<u16> = full.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let size = SIZE { cx: i32::try_from(width).ok()?, cy: i32::try_from(height).ok()? };
    let bitmap = unsafe {
        let factory: IShellItemImageFactory = match SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) {
            Ok(factory) => factory,
            Err(e) => {
                log::debug!("shell item for {}: {e}", path.display());
                return None;
            }
        };
        match factory.GetImage(size, if or_icon { SIIGBF_RESIZETOFIT } else { SIIGBF_THUMBNAILONLY }) {
            Ok(bitmap) if !bitmap.is_invalid() => Bitmap(bitmap),
            Ok(_) => return None,
            Err(e) => {
                log::debug!("shell thumbnail of {}: {e}", path.display());
                return None;
            }
        }
    };
    read_bitmap(&bitmap)
}

/// The bitmap's pixels as 32-bit top-down BGRA (`GetDIBits` into a `BITMAPINFOHEADER(width, -height, 32)`), made
/// opaque.
fn read_bitmap(bitmap: &Bitmap) -> Option<image::RgbaImage> {
    unsafe {
        let mut info = BITMAP::default();
        let len = std::mem::size_of::<BITMAP>() as i32;
        if GetObjectW(HGDIOBJ(bitmap.0.0), len, Some(&mut info as *mut BITMAP as *mut _)) != len {
            return None;
        }
        let (w, h) = (u32::try_from(info.bmWidth).ok()?, u32::try_from(info.bmHeight.checked_abs()?).ok()?);
        if w == 0 || h == 0 {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: w.checked_mul(h)?.checked_mul(4)?,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; header.bmiHeader.biSizeImage as usize];
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(dc, bitmap.0, 0, h, Some(bgra.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != h as i32 {
            return None;
        }
        super::opaque_rgba(bgra, w, h)
    }
}
