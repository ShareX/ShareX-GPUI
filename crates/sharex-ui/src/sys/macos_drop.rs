//! Taking text and images dropped on a window on macOS. GPUI's `NSWindow` is a drag destination for file names only
//! (`NSFilenamesPboardType`) and reports files only (#436). For a window with a target, this gives the window a
//! subclass of its class, as Key-Value Observing does, which registers the text, image and file promise types as well
//! and answers the drags that carry no file names itself; any drag with file names goes on to GPUI's own methods, so
//! files still come as GPUI's file drops (`on_drop::<ExternalPaths>`) and the window keeps those, as on X11 and
//! Wayland.
//!
//! A drag with text that is not empty, or with promised files (as a browser drags an image), is taken: its text
//! (`public.utf8-plain-text`), its image (`public.png`, else `public.tiff`, kept encoded as on Windows) and whether it
//! promises files are read once, when it comes over the window, and dropped as they were read. A drag with only an
//! image isn't taken, as `DropData::kind` says. Promised files are not received, as `DragDropUpload` cannot upload the
//! virtual files of a drag on Windows either: the drop uploads the image when it decodes, otherwise the text.
//!
//! AppKit calls the methods inside its event dispatch, where the app may be in use, so they only queue an event; a task
//! hands the events to the window's handler, as on Windows.

use super::drop_queue::Queue;
use crate::drop_target::{BitmapFormat, DropBitmap, DropData, DropEvent};
use gpui::{App, Window, WindowId};
use objc2::ffi::{object_setClass, NSUInteger};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_foundation::{NSArray, NSString};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::rc::Rc;

/// The prefix of the subclasses' names.
const PREFIX: &str = "ShareXDrop_";

/// The file names GPUI reads (`NSFilenamesPboardType`).
const FILE_NAMES: &str = "NSFilenamesPboardType";
/// The text read (`NSPasteboardTypeString`).
const TEXT: &str = "public.utf8-plain-text";
/// The image types read, in the order they are preferred (`NSPasteboardTypePNG`, `NSPasteboardTypeTIFF`).
const IMAGES: [&str; 2] = ["public.png", "public.tiff"];
/// The types a drag that promises files has: `NSFilePromiseProvider`'s, and the older `NSFilesPromisePboardType`.
const PROMISES: [&str; 3] = ["com.apple.NSFilePromiseItemMetaData", "com.apple.pasteboard.promised-file-url", "Apple files promise pasteboard type"];

const DRAG_NONE: NSUInteger = 0;
const DRAG_COPY: NSUInteger = 1;

struct Target {
    window: WindowId,
    queue: Rc<Queue>,
    /// What the drag over the window carries, when the window takes it rather than GPUI.
    data: RefCell<Option<DropData>>,
    /// The window took the last drop, so GPUI isn't told the drag concluded.
    dropped: Cell<bool>,
    /// The drag over the window carries text or an image but nothing ShareX takes (an image alone, empty text), so it
    /// is refused to the end rather than passed to GPUI, which would show it as accepted and report it dropped.
    refused: Cell<bool>,
}

thread_local! {
    /// The targets, by their `NSWindow`'s address.
    static TARGETS: RefCell<HashMap<usize, Rc<Target>>> = RefCell::new(HashMap::new());
    /// The subclass made for each window class, by the class's name.
    static SUBCLASSES: RefCell<HashMap<String, &'static AnyClass>> = RefCell::new(HashMap::new());
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

fn target(this: &AnyObject) -> Option<Rc<Target>> {
    TARGETS.with_borrow(|t| t.get(&(this as *const AnyObject as usize)).cloned())
}

/// The class the window had before it was given its subclass, whose methods are GPUI's. Looked for from the window's
/// class now, which another subclass (Key-Value Observing's) may have taken the place of since.
fn original_class(this: &AnyObject) -> &'static AnyClass {
    let mut class = this.class();
    while !class.name().to_bytes().starts_with(PREFIX.as_bytes()) {
        match class.superclass() {
            Some(s) => class = s,
            None => break,
        }
    }
    class.superclass().unwrap_or(class)
}

/// Whether the window's GPUI class answers `sel`, so it can be passed on to it.
fn gpui_answers(this: &AnyObject, sel: Sel) -> bool {
    original_class(this).instance_method(sel).is_some()
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// The bytes of `pasteboard`'s data of `kind`, if it has any.
///
/// # Safety
/// `pasteboard` is a live `NSPasteboard`.
unsafe fn data_for(pasteboard: &AnyObject, kind: &str) -> Option<Vec<u8>> {
    let data: *mut AnyObject = unsafe { msg_send![pasteboard, dataForType: &*ns(kind)] };
    let data = unsafe { data.as_ref() }?;
    let length: NSUInteger = unsafe { msg_send![data, length] };
    let bytes: *const c_void = unsafe { msg_send![data, bytes] };
    if bytes.is_null() || length == 0 {
        return Some(Vec::new());
    }
    Some(unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), length) }.to_vec())
}

/// What a drag carries that ShareX reads, or `None` when it has file names, which GPUI takes.
///
/// # Safety
/// `info` is the `NSDraggingInfo` AppKit passed to a dragging method.
unsafe fn read_drag(info: *mut AnyObject) -> Option<DropData> {
    let info = unsafe { info.as_ref() }?;
    let pasteboard: *mut AnyObject = unsafe { msg_send![info, draggingPasteboard] };
    let pasteboard = unsafe { pasteboard.as_ref() }?;
    let names: *mut AnyObject = unsafe { msg_send![pasteboard, propertyListForType: &*ns(FILE_NAMES)] };
    if !names.is_null() {
        return None;
    }
    let types: *mut NSArray<NSString> = unsafe { msg_send![pasteboard, types] };
    let types: Vec<String> = unsafe { types.as_ref() }.map(|t| t.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
    let text: *mut NSString = unsafe { msg_send![pasteboard, stringForType: &*ns(TEXT)] };
    let text = unsafe { text.as_ref() }.map(|t| t.to_string());
    let bitmap = IMAGES.iter().find_map(|kind| unsafe { data_for(pasteboard, kind) }.filter(|b| !b.is_empty()));
    Some(drop_data(&types, text, bitmap))
}

/// What a drag with these pasteboard types, text and image carries.
fn drop_data(types: &[String], text: Option<String>, image: Option<Vec<u8>>) -> DropData {
    DropData {
        files: Vec::new(),
        virtual_files: types.iter().any(|t| PROMISES.contains(&t.as_str())),
        bitmap: image.map(|bytes| DropBitmap { format: BitmapFormat::Encoded, bytes }),
        text,
    }
}

extern "C-unwind" fn dragging_entered(this: &AnyObject, _: Sel, info: *mut AnyObject) -> NSUInteger {
    if let Some(target) = target(this) {
        let had = target.data.take().is_some();
        target.refused.set(false);
        // SAFETY: AppKit passes the drag's `NSDraggingInfo`.
        match unsafe { read_drag(info) } {
            Some(data) => {
                if let Some(kind) = data.kind() {
                    *target.data.borrow_mut() = Some(data);
                    target.queue.push(DropEvent::Enter(kind));
                    return DRAG_COPY;
                }
                if had {
                    target.queue.push(DropEvent::Leave);
                }
                target.refused.set(true);
                return DRAG_NONE;
            }
            None if had => target.queue.push(DropEvent::Leave),
            None => {}
        }
    }
    if !gpui_answers(this, sel!(draggingEntered:)) {
        return DRAG_NONE;
    }
    // SAFETY: the original class is the window's GPUI class, which answers the selector.
    unsafe { msg_send![super(this, original_class(this)), draggingEntered: info] }
}

extern "C-unwind" fn dragging_updated(this: &AnyObject, _: Sel, info: *mut AnyObject) -> NSUInteger {
    match target(this) {
        Some(t) if t.data.borrow().is_some() => DRAG_COPY,
        Some(t) if t.refused.get() => DRAG_NONE,
        _ if !gpui_answers(this, sel!(draggingUpdated:)) => DRAG_NONE,
        // SAFETY: as in `dragging_entered`.
        _ => unsafe { msg_send![super(this, original_class(this)), draggingUpdated: info] },
    }
}

extern "C-unwind" fn dragging_exited(this: &AnyObject, _: Sel, info: *mut AnyObject) {
    if let Some(t) = target(this)
        && t.data.take().is_some()
    {
        t.queue.push(DropEvent::Leave);
        return;
    }
    if target(this).is_some_and(|t| t.refused.take()) {
        return;
    }
    if gpui_answers(this, sel!(draggingExited:)) {
        // SAFETY: as in `dragging_entered`.
        unsafe { msg_send![super(this, original_class(this)), draggingExited: info] }
    }
}

extern "C-unwind" fn perform_drag_operation(this: &AnyObject, _: Sel, info: *mut AnyObject) -> Bool {
    if let Some(t) = target(this)
        && let Some(data) = t.data.take()
    {
        t.queue.push(DropEvent::Drop(data));
        t.dropped.set(true);
        return Bool::YES;
    }
    if target(this).is_some_and(|t| t.refused.get()) || !gpui_answers(this, sel!(performDragOperation:)) {
        // AppKit sends no conclusion or exit after a NO, so `refused` stays set until the next drag's entry clears it.
        return Bool::NO;
    }
    // SAFETY: as in `dragging_entered`.
    unsafe { msg_send![super(this, original_class(this)), performDragOperation: info] }
}

extern "C-unwind" fn conclude_drag_operation(this: &AnyObject, _: Sel, info: *mut AnyObject) {
    // GPUI's conclusion ends a file drag; a drop the window took or refused is over already.
    if target(this).is_some_and(|t| t.dropped.take() | t.refused.take()) || !gpui_answers(this, sel!(concludeDragOperation:)) {
        return;
    }
    // SAFETY: as in `dragging_entered`.
    unsafe { msg_send![super(this, original_class(this)), concludeDragOperation: info] }
}

/// Whether `class` is one of the subclasses or descends from one, as a class Key-Value Observing put in place of one
/// does. A window of such a class has its subclass already; another on top would make [`original_class`] find the
/// outer one, whose superclass is a subclass again, and a call passed on to GPUI would call itself.
fn has_subclass(class: &'static AnyClass) -> bool {
    std::iter::successors(Some(class), |c| c.superclass()).any(|c| c.name().to_bytes().starts_with(PREFIX.as_bytes()))
}

/// The subclass of `class` that answers the drags, made once per class.
fn subclass(class: &'static AnyClass) -> Option<&'static AnyClass> {
    let name = class.name().to_string_lossy().into_owned();
    if let Some(s) = SUBCLASSES.with_borrow(|s| s.get(&name).copied()) {
        return Some(s);
    }
    let full = CString::new(format!("{PREFIX}{name}")).ok()?;
    let made = match ClassBuilder::new(&full, class) {
        Some(mut builder) => {
            // SAFETY: each function has the selector's types: an `NSDraggingInfo` in, and `NSDragOperation` (an
            // `NSUInteger`), `BOOL` or nothing out.
            unsafe {
                builder.add_method(sel!(draggingEntered:), dragging_entered as extern "C-unwind" fn(_, _, _) -> _);
                builder.add_method(sel!(draggingUpdated:), dragging_updated as extern "C-unwind" fn(_, _, _) -> _);
                builder.add_method(sel!(draggingExited:), dragging_exited as extern "C-unwind" fn(_, _, _));
                builder.add_method(sel!(performDragOperation:), perform_drag_operation as extern "C-unwind" fn(_, _, _) -> _);
                builder.add_method(sel!(concludeDragOperation:), conclude_drag_operation as extern "C-unwind" fn(_, _, _));
            }
            builder.register()
        }
        // Made already, by a ShareX window of this class that has since been forgotten.
        None => AnyClass::get(&full)?,
    };
    SUBCLASSES.with_borrow_mut(|s| s.insert(name, made));
    Some(made)
}

pub fn register_drop_target(window: &Window, cx: &mut App, on_event: Box<dyn Fn(DropEvent, &mut App)>) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(ns_window) = super::macos_dialogs::ns_window(window, mtm) else { return false };
    let object: &AnyObject = &ns_window;
    let key = object as *const AnyObject as usize;
    if !has_subclass(object.class()) {
        let Some(class) = subclass(object.class()) else { return false };
        // SAFETY: the subclass adds methods only, no instance variables, so the window's memory fits it; this runs on
        // the main thread, where AppKit uses the window.
        unsafe { object_setClass(object as *const AnyObject as *mut AnyObject, class) };
    }
    let mut types: Vec<&str> = vec![FILE_NAMES, TEXT];
    types.extend(IMAGES);
    types.extend(PROMISES);
    let types: Vec<Retained<NSString>> = types.into_iter().map(ns).collect();
    let types = NSArray::from_retained_slice(&types);
    // SAFETY: a live `NSWindow`, on the main thread.
    let () = unsafe { msg_send![object, registerForDraggedTypes: &*types] };
    if !INSTALLED.replace(true) {
        // A closed window's target goes, which ends its task. Its address may be given to a new window later.
        cx.on_window_closed(|_, id| {
            TARGETS.with_borrow_mut(|targets| {
                targets.retain(|_, t| {
                    let open = t.window != id;
                    if !open {
                        t.queue.close();
                    }
                    open
                })
            })
        })
        .detach();
    }
    let queue = Rc::new(Queue::default());
    let target = Rc::new(Target { window: window.window_handle().window_id(), queue: queue.clone(), data: RefCell::new(None), dropped: Cell::new(false), refused: Cell::new(false) });
    if let Some(old) = TARGETS.with_borrow_mut(|t| t.insert(key, target)) {
        old.queue.close();
    }
    queue.serve(cx, on_event);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drop_target::{DropKind, DropUpload};

    fn types(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    fn png() -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(3, 2, image::Rgb([200, 10, 30]))).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn dragged_text_uploads_as_text() {
        let data = drop_data(&types(&[TEXT]), Some("hello".into()), None);
        assert_eq!(data.kind(), Some(DropKind::Text));
        assert_eq!(data.into_upload(), Some(DropUpload::Text("hello".into())));
        assert_eq!(drop_data(&types(&[TEXT]), Some(String::new()), None).kind(), None);
    }

    #[test]
    fn a_browser_image_drag_promises_files_and_uploads_its_image() {
        let data = drop_data(&types(&["public.tiff", PROMISES[0], "public.url"]), Some("https://example.com/a.png".into()), Some(png()));
        assert_eq!(data.kind(), Some(DropKind::Files));
        let Some(DropUpload::Image { bitmap, or_text }) = data.into_upload() else { panic!("no image") };
        assert_eq!(bitmap.decode().map(|i| i.dimensions()), Some((3, 2)));
        assert_eq!(or_text.as_deref(), Some("https://example.com/a.png"));
    }

    #[test]
    fn an_image_alone_is_not_taken() {
        assert_eq!(drop_data(&types(&["public.png"]), None, Some(png())).kind(), None);
    }

    /// Registering a window again, after Key-Value Observing has put its own subclass on top of ShareX's, doesn't add
    /// another, and one made for a class is found as already in place.
    #[test]
    fn a_window_gets_one_subclass() {
        let base = AnyClass::get(c"NSObject").unwrap();
        let ours = subclass(base).unwrap();
        assert!(ours.name().to_bytes().starts_with(PREFIX.as_bytes()));
        assert!(has_subclass(ours));
        let kvo = ClassBuilder::new(c"NSKVONotifying_ShareXDropTest", ours).unwrap().register();
        assert!(has_subclass(kvo));
        assert!(!has_subclass(base));
    }

    #[test]
    fn a_tiff_decodes() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))).write_to(&mut bytes, image::ImageFormat::Tiff).unwrap();
        let bitmap = DropBitmap { format: BitmapFormat::Encoded, bytes: bytes.into_inner() };
        assert_eq!(bitmap.decode().map(|i| i.dimensions()), Some((2, 2)));
    }
}
