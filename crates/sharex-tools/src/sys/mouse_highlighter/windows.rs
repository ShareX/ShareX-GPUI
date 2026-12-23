//! Mouse highlighter on Windows: a `WH_MOUSE_LL` hook on its own thread (`MouseHighlighterMouseHook`) and a layered,
//! click-through window per monitor drawn with `UpdateLayeredWindow` (`MouseHighlighterOverlayWindow`).

use super::input_buffer::InputBuffer;
use super::RawButtonEvent;
use crate::mouse_highlighter::{Button, Rect};
use crate::sys::windows::wide;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, PeekMessageW,
    PostThreadMessageW, RegisterClassW, SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx, UpdateLayeredWindow,
    HHOOK, HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    ULW_ALPHA, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// What the hook thread hands the UI thread (`MouseHighlighterInputBuffer`). One hook at a time: the app runs one
/// highlighter.
static SHARED: InputBuffer = InputBuffer::new((0, 0));
static HOOK: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn hook_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && data != 0 {
        // SAFETY: for WH_MOUSE_LL, lParam points at an MSLLHOOKSTRUCT for the duration of the call.
        let info = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        let position = (info.pt.x, info.pt.y);
        SHARED.set_position(position);
        let m = message as u32;
        if matches!(m, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP) {
            let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
            let right = matches!(m, WM_RBUTTONDOWN | WM_RBUTTONUP);
            let button = if matches!(m, WM_MBUTTONDOWN | WM_MBUTTONUP) {
                Button::Middle
            } else if right != swapped {
                Button::Secondary
            } else {
                Button::Primary
            };
            let pressed = matches!(m, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
            SHARED.publish(RawButtonEvent { button, pressed, position, at: Instant::now() });
        }
    }
    unsafe { CallNextHookEx(HOOK.load(Ordering::Relaxed) as HHOOK, code, message, data) }
}

/// `MouseHighlighterMouseHook`: the hook runs on its own thread with its own message loop, removed when dropped.
pub struct MouseInput {
    thread: Option<std::thread::JoinHandle<()>>,
    thread_id: u32,
    failure: std::sync::Arc<Mutex<Option<String>>>,
}

impl MouseInput {
    pub fn start() -> anyhow::Result<MouseInput> {
        if HOOK.load(Ordering::SeqCst) != 0 {
            anyhow::bail!("mouse highlighting is already running");
        }
        let mut cursor = POINT { x: 0, y: 0 };
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) };
        SHARED.reset((cursor.x, cursor.y));
        let failure = std::sync::Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let thread_failure = failure.clone();
        let thread = std::thread::Builder::new().name("ShareX mouse highlighter input".into()).spawn(move || {
            let thread_id = unsafe { GetCurrentThreadId() };
            // The queue exists before the thread reports ready, so the quit message can always be posted.
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), module, 0) };
            if hook.is_null() {
                let _ = ready_tx.send(Err(std::io::Error::last_os_error().to_string()));
                return;
            }
            HOOK.store(hook as u64, Ordering::SeqCst);
            let _ = ready_tx.send(Ok(thread_id));
            loop {
                let result = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                if result == -1 {
                    if let Ok(mut f) = thread_failure.lock() {
                        *f = Some(std::io::Error::last_os_error().to_string());
                    }
                    break;
                }
                if result == 0 {
                    break;
                }
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            unsafe { UnhookWindowsHookEx(hook) };
            HOOK.store(0, Ordering::SeqCst);
        })?;
        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(MouseInput { thread: Some(thread), thread_id, failure }),
            Ok(Err(e)) => {
                let _ = thread.join();
                anyhow::bail!("{e}")
            }
            Err(_) => {
                let _ = thread.join();
                anyhow::bail!("the mouse hook thread stopped")
            }
        }
    }

    pub fn position(&self) -> (i32, i32) {
        SHARED.position()
    }

    pub fn pressed(&self) -> [bool; 3] {
        SHARED.pressed()
    }

    /// The button events since the last call, and whether the queue overflowed in between (`ConsumeOverflow`).
    pub fn drain(&self) -> (bool, Vec<RawButtonEvent>) {
        SHARED.drain()
    }

    /// Why the hook's message loop stopped, when it failed.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|f| f.clone())
    }
}

impl Drop for MouseInput {
    fn drop(&mut self) {
        // The hook is removed by its own thread.
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const CLASS_NAME: &str = "ShareX.MouseHighlighterOverlay";
static CLASS_REGISTERED: AtomicU32 = AtomicU32::new(0);

/// Never takes a click or the activation (`HTTRANSPARENT`, `MA_NOACTIVATE`).
unsafe extern "system" fn overlay_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// `MouseHighlighterOverlayWindow`: a layered, click-through, topmost window on one monitor, shown only over the
/// effects' rectangle.
pub struct Overlay {
    hwnd: HWND,
    screen: Rect,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    capacity: (i32, i32),
    visible: bool,
}

impl Overlay {
    pub fn new(screen: Rect) -> anyhow::Result<Overlay> {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class = wide(CLASS_NAME);
        if CLASS_REGISTERED.swap(1, Ordering::SeqCst) == 0 {
            let wc = WNDCLASSW { lpfnWndProc: Some(overlay_proc), hInstance: module, lpszClassName: class.as_ptr(), ..unsafe { std::mem::zeroed() } };
            if unsafe { RegisterClassW(&wc) } == 0 {
                CLASS_REGISTERED.store(0, Ordering::SeqCst);
                anyhow::bail!("registering the overlay window class failed: {}", std::io::Error::last_os_error());
            }
        }
        let title = wide("ShareX - Mouse highlighter overlay");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                screen.x,
                screen.y,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            anyhow::bail!("creating the overlay window failed: {}", std::io::Error::last_os_error());
        }
        Ok(Overlay { hwnd, screen, dc: std::ptr::null_mut(), bitmap: std::ptr::null_mut(), previous: std::ptr::null_mut(), bits: std::ptr::null_mut(), capacity: (0, 0), visible: false })
    }

    pub fn screen(&self) -> Rect {
        self.screen
    }

    /// `EnsureBuffer`: a DIB at least `w` x `h`, grown or shrunk in steps of 64 so a growing ripple reuses it.
    fn ensure_buffer(&mut self, w: i32, h: i32) -> anyhow::Result<()> {
        let (cw, ch) = self.capacity;
        if !self.bits.is_null() && w <= cw && h <= ch && w >= cw / 4 && h >= ch / 4 {
            return Ok(());
        }
        self.release_buffer();
        let (bw, bh) = ((w + 63) / 64 * 64, (h + 63) / 64 * 64);
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bw,
            biHeight: -bh,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
        if dc.is_null() || bitmap.is_null() || bits.is_null() {
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                if !dc.is_null() {
                    DeleteDC(dc);
                }
            }
            anyhow::bail!("could not allocate the mouse highlighter bitmap");
        }
        self.previous = unsafe { SelectObject(dc, bitmap) };
        self.dc = dc;
        self.bitmap = bitmap;
        self.bits = bits as *mut u8;
        self.capacity = (bw, bh);
        Ok(())
    }

    fn release_buffer(&mut self) {
        unsafe {
            if !self.dc.is_null() && !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
        self.dc = std::ptr::null_mut();
        self.bitmap = std::ptr::null_mut();
        self.previous = std::ptr::null_mut();
        self.bits = std::ptr::null_mut();
        self.capacity = (0, 0);
    }

    /// `Refresh`: shows `pixmap` (premultiplied RGBA) at `bounds`, or hides the window with nothing to show.
    pub fn show(&mut self, frame: Option<(Rect, &tiny_skia::Pixmap)>) -> anyhow::Result<()> {
        let Some((bounds, pixmap)) = frame.filter(|(b, _)| b.width > 0 && b.height > 0) else {
            if self.visible {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                self.visible = false;
            }
            return Ok(());
        };
        self.ensure_buffer(bounds.width, bounds.height)?;
        let stride = self.capacity.0 as usize * 4;
        let (w, h) = (bounds.width.min(pixmap.width() as i32) as usize, bounds.height.min(pixmap.height() as i32) as usize);
        let src = pixmap.data();
        for y in 0..h {
            // SAFETY: the DIB is `capacity` pixels wide and at least `h` high; row `y` holds `w` pixels.
            let row = unsafe { std::slice::from_raw_parts_mut(self.bits.add(y * stride), w * 4) };
            let from = &src[y * pixmap.width() as usize * 4..][..w * 4];
            for (d, s) in row.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
                d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
            }
        }
        let destination = POINT { x: bounds.x, y: bounds.y };
        let source = POINT { x: 0, y: 0 };
        let size = SIZE { cx: bounds.width, cy: bounds.height };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let ok = unsafe { UpdateLayeredWindow(self.hwnd, std::ptr::null_mut(), &destination, &size, self.dc, &source, 0, &blend, ULW_ALPHA) };
        if ok == 0 {
            anyhow::bail!("UpdateLayeredWindow failed: {}", std::io::Error::last_os_error());
        }
        if !self.visible {
            unsafe { SetWindowPos(self.hwnd, HWND_TOPMOST, bounds.x, bounds.y, bounds.width, bounds.height, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
            self.visible = true;
        }
        Ok(())
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.release_buffer();
        unsafe { DestroyWindow(self.hwnd) };
    }
}
