//! Taking files, bitmaps and text dropped on a window on Windows, as Avalonia's `OleDropTarget` does for a window with
//! `DragDrop.AllowDrop`: ShareX's own OLE drop target replaces the one GPUI registers (which reads `CF_HDROP` only).
//! A drag with files (`CF_HDROP` paths that exist, or virtual files) or text (`CF_UNICODETEXT`) that is not empty gets
//! the copy effect, any other gets none. The bitmap (`image/png`, `PNG`, `CF_DIB`, `CF_DIBV5` or `CF_BITMAP`, the first
//! one offered, in the order of `ClipboardFormatRegistry.ImageFormats`) is read only for a drop with no local files.
//! There is no drag image over the window, as Avalonia uses no `IDropTargetHelper`.
//!
//! OLE calls the target on the UI thread while it pumps messages, where the app may be in use, so the target only
//! reads the drag and queues an event; a task hands the events to the window's handler. GPUI revokes the target when
//! the window is destroyed, which releases it and ends that task.
//!
//! The window's own file drag is the exception: its drag loop runs inside one of the app's tasks, so no other task runs
//! until it returns, and a queued event would only arrive after the drop. Its events go to the handler at once, while
//! the app is free (it is, between messages of that loop), else to the queue.

use crate::drop_target::{own_drag_accepted, text_from_utf16, virtual_file_count, BitmapFormat, DropBitmap, DropData, DropEvent, DropKind};
use gpui::{point, px, AnyWindowHandle, App, AppContext, AsyncApp, Pixels, Point, Window, WindowId};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use super::drop_queue::Queue;
use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use windows::core::{implement, w, Ref, PCWSTR};
use windows::Win32::Foundation::{HGLOBAL, HWND, POINTL, S_OK};
use windows::Win32::Graphics::Gdi::{GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HGDIOBJ};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, TYMED, TYMED_GDI, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// A window's drop event handler.
type Handler = Rc<dyn Fn(DropEvent, &mut App)>;

/// UI-thread-bound state of an OLE `IDropTarget`.
///
/// `windows-core` 0.101 requires `#[implement]` types to be `Send + Sync`. OLE's `RegisterDragDrop`
/// binds an `IDropTarget` to the window's STA UI thread, so callbacks and final release happen on
/// that thread; `thread` guards every access.
struct StaDropTarget {
    thread: std::thread::ThreadId,
    queue: Rc<Queue>,
    /// The window the target is on, whose own file drags it does not take.
    window: WindowId,
    /// Its native window, for the pointer's place in it.
    hwnd: HWND,
    /// The app and the window's handler, for the events of the window's own drag.
    app: AsyncApp,
    handle: AnyWindowHandle,
    on_event: Handler,
    /// The drag over the window has files or text (`UpdateDragState`).
    supported: Cell<bool>,
}

// SAFETY: `RegisterDragDrop` / `RevokeDragDrop` run on the window's STA UI thread and `Agile = false`
// keeps the COM object apartment-bound; all access is asserted to happen on `self.thread`.
unsafe impl Send for StaDropTarget {}
unsafe impl Sync for StaDropTarget {}

#[implement(IDropTarget, Agile = false)]
struct DropTarget(StaDropTarget);

impl Drop for DropTarget {
    fn drop(&mut self) {
        if std::thread::current().id() == self.0.thread {
            self.0.queue.close();
        }
    }
}

impl DropTarget {
    fn inner(&self) -> &StaDropTarget {
        assert_eq!(std::thread::current().id(), self.0.thread, "IDropTarget accessed off the UI STA thread");
        &self.0
    }
    /// The copy effect for a drag the window takes, if the source allows it.
    fn effect(&self, allowed: DROPEFFECT) -> DROPEFFECT {
        if self.inner().supported.get() && allowed.0 & DROPEFFECT_COPY.0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT_NONE }
    }

    /// The drag is a file drag this window started (`_thumbnailDragSource` is set), which it does not take.
    fn own_drag(&self) -> bool {
        super::windows_drag::file_drag_source() == Some(self.inner().window)
    }

    /// A point on the screen in the window's logical coordinates, as GPUI lays the window out.
    fn client_point(&self, screen: &POINTL) -> Point<Pixels> {
        let hwnd = self.inner().hwnd;
        let mut p = windows_sys::Win32::Foundation::POINT { x: screen.x, y: screen.y };
        let dpi = unsafe {
            windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd.0, &mut p);
            windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd.0)
        };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        point(px(p.x as f32 / scale), px(p.y as f32 / scale))
    }

    /// Hands an event of the window's own drag to its handler now, or queues it while the app is in use.
    fn deliver_now(&self, event: DropEvent) {
        let inner = self.inner();
        let mut app = inner.app.clone();
        let on_event = inner.on_event.clone();
        let now = event.clone();
        // Deferred: the handler updates the window, which is taken while this runs; the defer runs right after, still
        // inside this call.
        if app.update_window(inner.handle, move |_, _, cx| cx.defer(move |cx| on_event(now, cx))).is_err() {
            inner.queue.push(event);
        }
    }

    /// The window's own drag over it: where the pointer is, and the copy effect where the window takes it.
    fn own_over(&self, screen: &POINTL, effect: *mut DROPEFFECT) {
        self.deliver_now(DropEvent::OwnOver(self.client_point(screen)));
        unsafe { *effect = if own_drag_accepted() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
    }
}

fn format_etc(id: u16, tymed: TYMED) -> FORMATETC {
    FORMATETC { cfFormat: id, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: tymed.0 as u32 }
}

fn hglobal_format(id: u16) -> FORMATETC {
    format_etc(id, TYMED_HGLOBAL)
}

/// A registered drag format's id (`RegisterClipboardFormatW`), looked up once.
fn registered(cell: &'static OnceLock<u16>, name: PCWSTR) -> u16 {
    *cell.get_or_init(|| unsafe { RegisterClipboardFormatW(name) } as u16)
}

fn png_mime_format() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    registered(&ID, w!("image/png"))
}

fn png_format() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    registered(&ID, w!("PNG"))
}

fn file_group_descriptor_format() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    registered(&ID, w!("FileGroupDescriptorW"))
}

fn file_contents_format() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    registered(&ID, w!("FileContents"))
}

/// Whether the drag offers `format` (`QueryGetData`).
fn offers(data: &IDataObject, format: &FORMATETC) -> bool {
    format.cfFormat != 0 && unsafe { data.QueryGetData(format) } == S_OK
}

/// The bytes of the drag's `format` as an `HGLOBAL`: the whole allocation, as `ReadBytesFromHGlobal` copies it.
fn read_hglobal(data: &IDataObject, format: &FORMATETC) -> Option<Vec<u8>> {
    unsafe {
        let mut medium = data.GetData(format).ok()?;
        let global = medium.u.hGlobal;
        let bytes = if medium.tymed == TYMED_HGLOBAL.0 as u32 && !global.is_invalid() { global_bytes(global) } else { None };
        ReleaseStgMedium(&mut medium);
        bytes
    }
}

unsafe fn global_bytes(global: HGLOBAL) -> Option<Vec<u8>> {
    unsafe {
        let size = GlobalSize(global);
        let pointer = GlobalLock(global) as *const u8;
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

/// The formats the drag lists (`EnumFormatEtc`), as Avalonia's `ProvideFormats` reads them.
fn listed_formats(data: &IDataObject) -> Vec<u16> {
    let mut formats = Vec::new();
    unsafe {
        let Ok(list) = data.EnumFormatEtc(DATADIR_GET.0 as u32) else { return formats };
        let _ = list.Reset();
        loop {
            let mut item = [FORMATETC::default()];
            let mut fetched = 0u32;
            if list.Next(&mut item, Some(&mut fetched)) != S_OK || fetched == 0 {
                break;
            }
            if !item[0].ptd.is_null() {
                CoTaskMemFree(Some(item[0].ptd as *const _));
            }
            formats.push(item[0].cfFormat);
        }
    }
    formats
}

/// The files of the drag that exist (`CF_HDROP`, kept by `TryCreateBclStorageItem` when the file or folder exists).
fn read_files(data: &IDataObject) -> Vec<PathBuf> {
    let format = hglobal_format(CF_HDROP.0);
    let mut files = Vec::new();
    unsafe {
        if !offers(data, &format) {
            return files;
        }
        let Ok(mut medium) = data.GetData(&format) else { return files };
        if !medium.u.hGlobal.is_invalid() {
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buffer = vec![0u16; len + 1];
                let copied = DragQueryFileW(drop, i, Some(&mut buffer)) as usize;
                if copied > 0 {
                    files.push(PathBuf::from(OsString::from_wide(&buffer[..copied])));
                }
            }
        }
        ReleaseStgMedium(&mut medium);
    }
    files.retain(|p| p.exists());
    files
}

/// Whether the drag has virtual files: no `CF_HDROP`, `FileContents` listed and a `FileGroupDescriptorW` with entries
/// (`ProvideFormats` and `OleVirtualFileData.TryCreateFiles`). Unlike Avalonia it does not ask for each file's contents
/// while the drag is over the window, so a source that lists files it cannot give still counts as files.
fn has_virtual_files(data: &IDataObject) -> bool {
    let formats = listed_formats(data);
    if formats.contains(&CF_HDROP.0) || !formats.contains(&file_contents_format()) {
        return false;
    }
    let format = hglobal_format(file_group_descriptor_format());
    offers(data, &format) && read_hglobal(data, &format).is_some_and(|d| virtual_file_count(&d) > 0)
}

/// The text of the drag (`CF_UNICODETEXT`).
fn read_text(data: &IDataObject) -> Option<String> {
    let format = hglobal_format(CF_UNICODETEXT.0);
    unsafe {
        if !offers(data, &format) {
            return None;
        }
        let mut medium = data.GetData(&format).ok()?;
        let global = medium.u.hGlobal;
        let mut text = None;
        if !global.is_invalid() {
            let units = GlobalSize(global) / 2;
            let pointer = GlobalLock(global) as *const u16;
            if !pointer.is_null() {
                // Only the units up to the NUL are text; the allocation may be padded with uninitialized memory.
                let len = (0..units).find(|&i| *pointer.add(i) == 0).unwrap_or(units);
                text = Some(text_from_utf16(std::slice::from_raw_parts(pointer, len)));
                let _ = GlobalUnlock(global);
            }
        }
        ReleaseStgMedium(&mut medium);
        text
    }
}

/// The bitmap of the drag: the first image format it offers, as it comes, or `None` when that one cannot be read
/// (`TryGetContainedFormat`, then `TryGet`; a later format is not tried).
fn read_bitmap(data: &IDataObject) -> Option<DropBitmap> {
    for id in [png_mime_format(), png_format()] {
        let format = hglobal_format(id);
        if offers(data, &format) {
            return read_hglobal(data, &format).map(|bytes| DropBitmap { format: BitmapFormat::Encoded, bytes });
        }
    }
    for id in [CF_DIB.0, CF_DIBV5.0] {
        let format = hglobal_format(id);
        if offers(data, &format) {
            return read_hglobal(data, &format).map(|bytes| DropBitmap { format: BitmapFormat::Dib, bytes });
        }
    }
    let format = format_etc(CF_BITMAP.0, TYMED_GDI);
    if !offers(data, &format) {
        return None;
    }
    unsafe {
        let mut medium = data.GetData(&format).ok()?;
        let bytes = if medium.tymed == TYMED_GDI.0 as u32 { hbitmap_dib(medium.u.hBitmap) } else { None };
        ReleaseStgMedium(&mut medium);
        bytes.map(|bytes| DropBitmap { format: BitmapFormat::Dib, bytes })
    }
}

/// A `CF_BITMAP` as a packed 32-bit bottom-up DIB, as `ReadDataFromGdi` draws it into a 32-bit DIB section.
fn hbitmap_dib(bitmap: HBITMAP) -> Option<Vec<u8>> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(HGDIOBJ(bitmap.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut BITMAP as *mut _)) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        if width <= 0 || height <= 0 || width as i64 * 4 * height as i64 > i32::MAX as i64 {
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        };
        let mut bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut pixels = vec![0u8; width as usize * 4 * height as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bitmap, 0, height as u32, Some(pixels.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != height {
            return None;
        }
        let mut dib = std::slice::from_raw_parts(&header as *const BITMAPINFOHEADER as *const u8, std::mem::size_of::<BITMAPINFOHEADER>()).to_vec();
        dib.extend_from_slice(&pixels);
        Some(dib)
    }
}

/// What the drag over the window is, for the overlay (`UpdateDropOverlay`). It reads no bitmap.
fn read_kind(data: &IDataObject) -> Option<DropKind> {
    let files = read_files(data);
    let virtual_files = files.is_empty() && has_virtual_files(data);
    DropData { files, virtual_files, bitmap: None, text: read_text(data) }.kind()
}

/// What the drag dropped on the window carries (`DragDropUpload`): the bitmap only when it has no local files.
fn read(data: &IDataObject) -> DropData {
    let files = read_files(data);
    let (virtual_files, bitmap) = if files.is_empty() { (has_virtual_files(data), read_bitmap(data)) } else { (false, None) };
    DropData { files, virtual_files, bitmap, text: read_text(data) }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let inner = self.inner();
        if self.own_drag() {
            inner.supported.set(false);
            self.own_over(point, effect);
            return Ok(());
        }
        let kind = data.ok().ok().and_then(read_kind);
        inner.supported.set(kind.is_some());
        if let Some(kind) = kind {
            inner.queue.push(DropEvent::Enter(kind));
        }
        unsafe { *effect = self.effect(*effect) };
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        if self.own_drag() {
            self.own_over(point, effect);
            return Ok(());
        }
        unsafe { *effect = self.effect(*effect) };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        let inner = self.inner();
        inner.supported.set(false);
        crate::drop_target::accept_own_drag(false);
        if self.own_drag() {
            self.deliver_now(DropEvent::Leave);
        } else {
            inner.queue.push(DropEvent::Leave);
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let inner = self.inner();
        if self.own_drag() {
            let accepted = own_drag_accepted();
            crate::drop_target::accept_own_drag(false);
            unsafe { *effect = if accepted { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
            self.deliver_now(DropEvent::OwnDrop(self.client_point(point)));
            return Ok(());
        }
        let accepted = self.effect(unsafe { *effect });
        inner.supported.set(false);
        let dropped =
            if accepted == DROPEFFECT_COPY { data.ok().ok().map(read).filter(DropData::is_supported) } else { None };
        unsafe { *effect = if dropped.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        inner.queue.push(match dropped {
            Some(d) => DropEvent::Drop(d),
            None => DropEvent::Leave,
        });
        Ok(())
    }
}

pub fn register_drop_target(window: &Window, cx: &mut App, on_event: Box<dyn Fn(DropEvent, &mut App)>) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return false };
    let hwnd = HWND(h.hwnd.get() as *mut std::ffi::c_void);
    let queue = Rc::new(Queue::default());
    let on_event: Handler = Rc::from(on_event);
    let target: IDropTarget = DropTarget(StaDropTarget {
        thread: std::thread::current().id(),
        queue: queue.clone(),
        window: window.window_handle().window_id(),
        hwnd,
        app: cx.to_async(),
        handle: window.window_handle(),
        on_event: on_event.clone(),
        supported: Cell::new(false),
    })
    .into();
    unsafe {
        // GPUI's target goes; OLE keeps a window's target until it is revoked, which GPUI does when it destroys it.
        let _ = RevokeDragDrop(hwnd);
        if let Err(e) = RegisterDragDrop(hwnd, &target) {
            log::warn!("cannot take text and image drops on this window: {e}");
            return false;
        }
    }
    drop(target);
    cx.spawn(async move |cx| {
        while let Some(event) = queue.next().await {
            cx.update(|cx| on_event(event, cx));
        }
    })
    .detach();
    true
}
