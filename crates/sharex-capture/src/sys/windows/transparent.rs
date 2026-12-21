//! The background window of the transparent window capture (`WindowsNativeWindow` and `CaptureWindowTransparentCore`):
//! a layered, never activated tool window at the capture rectangle, put right under the captured window in the
//! z-order and filled white, black and white again, with the screen captured after each.

use crate::PixelRect;
use anyhow::{bail, Result};
use image::RgbaImage;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IsZoomed, RegisterClassExW, SetWindowPos, ShowWindow, UpdateLayeredWindow, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::{from_wide, wide};

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// The window class `ShareX.TransparentCaptureBackground`, registered once.
fn class_name() -> &'static [u16] {
    static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let name = wide("ShareX.TransparentCaptureBackground");
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
            lpszClassName: name.as_ptr(),
            // SAFETY: the rest of the class is zero (no icon, cursor, brush or menu).
            ..unsafe { std::mem::zeroed() }
        };
        unsafe { RegisterClassExW(&class) };
        name
    })
}

/// The background window, destroyed when dropped.
struct Background {
    hwnd: HWND,
    rect: PixelRect,
}

impl Background {
    fn new(rect: PixelRect) -> Result<Background> {
        let title = wide("ShareX - Transparent capture background");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name().as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width as i32,
                rect.height as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            bail!("the background window could not be created");
        }
        Ok(Background { hwnd, rect })
    }

    /// `SetBackground`: the whole window one opaque colour, through `UpdateLayeredWindow`.
    fn fill(&self, rgb: [u8; 3]) -> Result<()> {
        let (w, h) = (self.rect.width as i32, self.rect.height as i32);
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let result = if dc.is_null() || dib.is_null() || bits.is_null() {
                Err(anyhow::anyhow!("the background bitmap could not be created"))
            } else {
                let previous = SelectObject(dc, dib);
                // SAFETY: the DIB holds w * h BGRA pixels.
                let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, w as usize * h as usize * 4);
                for px in pixels.as_chunks_mut::<4>().0 {
                    px.copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
                }
                let destination = POINT { x: self.rect.x, y: self.rect.y };
                let size = SIZE { cx: w, cy: h };
                let origin = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let ok = UpdateLayeredWindow(self.hwnd, std::ptr::null_mut(), &destination, &size, dc, &origin, 0, &blend, ULW_ALPHA) != 0;
                SelectObject(dc, previous);
                if ok { Ok(()) } else { Err(anyhow::anyhow!("UpdateLayeredWindow failed")) }
            };
            if !dib.is_null() {
                DeleteObject(dib);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            result
        }
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

/// `FlushCaptureBackground`: the compositor shows the new background before the capture.
fn flush() {
    unsafe { DwmFlush() };
    std::thread::sleep(std::time::Duration::from_millis(10));
}

/// The rectangle captured over white, black and white again with the background right under `window`. `None` when
/// the background could not be put under it (`SetWindowPos` failed), as ShareX then captures the window plainly.
pub fn capture_over_backgrounds(window: u64, rect: PixelRect, capture: &dyn Fn(PixelRect) -> Result<RgbaImage>) -> Result<Option<[RgbaImage; 3]>> {
    let background = Background::new(rect)?;
    background.fill([255, 255, 255])?;
    unsafe { ShowWindow(background.hwnd, SW_SHOWNOACTIVATE) };
    // Right under the captured window: `hWndInsertAfter` is the window the background goes behind.
    if unsafe { SetWindowPos(background.hwnd, window as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) } == 0 {
        return Ok(None);
    }
    flush();
    let white = capture(rect)?;
    background.fill([0, 0, 0])?;
    flush();
    let black = capture(rect)?;
    background.fill([255, 255, 255])?;
    flush();
    let white2 = capture(rect)?;
    Ok(Some([white, black, white2]))
}

/// Whether the window is maximized (`IsZoomed`): its shadow is off screen then.
pub fn is_maximized(window: u64) -> bool {
    unsafe { IsZoomed(window as HWND) != 0 }
}

/// Windows 11 or later (build 22000), whose window corners are rounded (`Helpers.IsWindows11OrGreater`).
pub fn is_windows_11() -> bool {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 {
        return false;
    }
    from_wide(&buf).trim().parse::<u32>().is_ok_and(|b| b >= 22000)
}
