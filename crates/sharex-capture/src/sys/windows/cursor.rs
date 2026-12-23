//! The mouse cursor as an image (`CursorData`, `WindowsImageInterop.FromIcon`), and keeping the pointer inside a
//! rectangle (`Helpers.LockCursorToWindow`).

use image::RgbaImage;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetObjectW, SelectObject, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CopyIcon, DestroyIcon, DrawIconEx, GetCursorInfo, GetIconInfo, LoadCursorW, CURSORINFO, CURSOR_SHOWING, DI_NORMAL,
    HICON, ICONINFO,
};

/// The visible cursor's image and the desktop pixel where its top left goes (the position minus the hotspot).
/// `background` gives the screen's color at a desktop pixel, for the parts of monochrome cursors that invert what is
/// under them.
pub fn cursor_image(background: &dyn Fn(i32, i32) -> Option<[u8; 3]>) -> Option<(RgbaImage, (i32, i32))> {
    unsafe {
        let mut info: CURSORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut info) == 0 || info.flags != CURSOR_SHOWING || info.hCursor.is_null() {
            return None;
        }
        let icon = CopyIcon(info.hCursor);
        if icon.is_null() {
            return None;
        }
        let result = icon_image(icon, |hotspot| (info.ptScreenPos.x - hotspot.0, info.ptScreenPos.y - hotspot.1), background);
        DestroyIcon(icon);
        result
    }
}

/// A system cursor (`LoadCursor` with an `IDC_*` id, such as 32512 for the arrow) as an image, its inverting pixels
/// drawn over black (`WindowsCursorBitmapRenderer.DrawCursorToBitmap`).
pub fn system_cursor_image(id: u32) -> Option<RgbaImage> {
    unsafe {
        let cursor = LoadCursorW(std::ptr::null_mut(), id as usize as *const u16);
        if cursor.is_null() {
            return None;
        }
        // Shared system cursors are not destroyed.
        icon_image(cursor as HICON, |_| (0, 0), &|_, _| None).map(|(image, _)| image)
    }
}

/// Draws an icon or cursor with alpha: drawn over black and over white, the difference is the alpha; inverting
/// (XOR) pixels are drawn over `background` instead. `place` turns the hotspot into the desktop position.
unsafe fn icon_image(icon: HICON, place: impl Fn((i32, i32)) -> (i32, i32), background: &dyn Fn(i32, i32) -> Option<[u8; 3]>) -> Option<(RgbaImage, (i32, i32))> {
    unsafe {
        let mut ii: ICONINFO = std::mem::zeroed();
        if GetIconInfo(icon, &mut ii) == 0 {
            return None;
        }
        let size = bitmap_size(if ii.hbmColor.is_null() { ii.hbmMask } else { ii.hbmColor });
        let has_color = !ii.hbmColor.is_null();
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask);
        }
        let (w, h) = size?;
        // A monochrome cursor's mask holds the AND and XOR halves stacked.
        let h = if has_color { h } else { h / 2 };
        if w <= 0 || h <= 0 {
            return None;
        }
        let at = place((ii.xHotspot as i32, ii.yHotspot as i32));
        let black = draw(icon, w, h, |_, _| [0, 0, 0])?;
        let white = draw(icon, w, h, |_, _| [255, 255, 255])?;
        let over_screen = draw(icon, w, h, |x, y| background(at.0 + x, at.1 + y).unwrap_or([0, 0, 0]))?;
        let mut out = RgbaImage::new(w as u32, h as u32);
        for (i, px) in out.pixels_mut().enumerate() {
            let d = black[i];
            let l = white[i];
            if l[0] < d[0] || l[1] < d[1] || l[2] < d[2] {
                // XOR pixels depend on what is under them; take them as drawn over the background.
                let c = over_screen[i];
                px.0 = [c[0], c[1], c[2], 255];
                continue;
            }
            let diff = (l[0] - d[0]).max(l[1] - d[1]).max(l[2] - d[2]) as u32;
            let alpha = 255 - diff.min(255);
            if alpha == 0 {
                continue;
            }
            let un = |c: u8| ((c as u32 * 255 / alpha).min(255)) as u8;
            px.0 = [un(d[0]), un(d[1]), un(d[2]), alpha as u8];
        }
        Some((out, at))
    }
}

unsafe fn bitmap_size(bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP) -> Option<(i32, i32)> {
    if bitmap.is_null() {
        return None;
    }
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    let n = unsafe { GetObjectW(bitmap as _, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) };
    (n != 0).then_some((bm.bmWidth, bm.bmHeight))
}

/// Draws the icon over a background and returns the RGB pixels, top row first.
unsafe fn draw(icon: HICON, w: i32, h: i32, background: impl Fn(i32, i32) -> [u8; 3]) -> Option<Vec<[u8; 3]>> {
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, dib as _);
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = background(x, y);
                let i = ((y * w + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&[b, g, r, 0]);
            }
        }
        DrawIconEx(dc, 0, 0, icon, w, h, 0, std::ptr::null_mut(), DI_NORMAL);
        // GDI may still hold the drawing back; the pixels are only complete once it has been carried out.
        GdiFlush();
        let out = pixels.chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect();
        SelectObject(dc, old);
        DeleteObject(dib as _);
        DeleteDC(dc);
        Some(out)
    }
}

/// Keeps the pointer inside `rect` (desktop pixels), or frees it with `None` (`ClipCursor`).
pub fn clip_cursor(rect: Option<(i32, i32, i32, i32)>) -> bool {
    unsafe {
        match rect {
            Some((x, y, w, h)) => {
                let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
                ClipCursor(&r) != 0
            }
            None => ClipCursor(std::ptr::null()) != 0,
        }
    }
}

