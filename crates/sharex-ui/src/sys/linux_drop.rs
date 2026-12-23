//! Taking text and images dropped on a window on X11 and Wayland. GPUI's Linux platform answers XDND and the Wayland
//! data device itself and reports files only; ShareX's copy of it (`gpui-fast-linux`, #436) hands a drag with no local
//! files to a handler instead when it is over a window with a target and offers one of the text types asked for here.
//! Files still come as GPUI's own file drops (`on_drop::<ExternalPaths>`), so a window keeps those as well. A drag
//! with text that is not empty is taken; its text, and its image when it offers one, are read once, when the drag comes
//! over the window, and dropped as they were read (a drop that comes before them waits for them, also when another
//! drag has come over the window meanwhile).
//!
//! Text is asked for as UTF-8 first (`text/plain;charset=utf-8`, then `UTF8_STRING`), then as `text/plain`, read as
//! UTF-8 too. The image is the first of `image/png` and `image/jpeg` the drag offers, as Avalonia reads it on X11
//! (#1255); it is kept encoded, as on Windows, so the drop uploads the image when it decodes and the text otherwise
//! (`DropData::into_upload`). A drag with an image and no text isn't taken, as `DropData::kind` says.
//!
//! The platform calls the handler inside its event dispatch, where the app may be in use, so the handler only queues an
//! event; a task hands the events to the window's handler, as on Windows.

use super::drop_queue::Queue;
use crate::drop_target::{BitmapFormat, DropBitmap, DropData, DropEvent};
use gpui::{App, Window, WindowId};
use gpui_platform_linux::external_drop::{self, DropWindow, ExternalDropEvent};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The text types asked for, in the order they are preferred.
const TEXT_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// The image types read as well, in the order they are preferred (Avalonia's X11 drop target).
const IMAGE_TYPES: [&str; 2] = ["image/png", "image/jpeg"];

struct Target {
    window: WindowId,
    queue: Rc<Queue>,
    /// What the drag over the window carries, when the window takes it.
    data: RefCell<Option<DropData>>,
}

thread_local! {
    static TARGETS: RefCell<HashMap<DropWindow, Rc<Target>>> = RefCell::new(HashMap::new());
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// The text of a drag's data: UTF-8 up to the first NUL, as `text_from_utf16` reads `CF_UNICODETEXT`.
pub(crate) fn text_from_utf8(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

/// What a drag the handler took carries: its text, and its image when one of [`IMAGE_TYPES`] was read with it.
fn drop_data(text: &[u8], image: Option<(String, Vec<u8>)>) -> DropData {
    let bitmap = image.map(|(_, bytes)| DropBitmap { format: BitmapFormat::Encoded, bytes });
    DropData { text: Some(text_from_utf8(text)), bitmap, ..Default::default() }
}

fn on_drag(window: DropWindow, event: ExternalDropEvent) {
    let Some(target) = TARGETS.with_borrow(|t| t.get(&window).cloned()) else { return };
    match event {
        ExternalDropEvent::Entered { data, extra, .. } => {
            let data = drop_data(&data, extra);
            match data.kind() {
                Some(kind) => {
                    *target.data.borrow_mut() = Some(data);
                    target.queue.push(DropEvent::Enter(kind));
                }
                None => *target.data.borrow_mut() = None,
            }
        }
        ExternalDropEvent::Moved { .. } => {}
        ExternalDropEvent::Exited => {
            if target.data.take().is_some() {
                target.queue.push(DropEvent::Leave);
            }
        }
        ExternalDropEvent::Dropped { .. } => {
            if let Some(data) = target.data.take() {
                target.queue.push(DropEvent::Drop(data));
            }
        }
        // An earlier drag's drop, read after a newer drag came (#1384): the newer drag's data stays as it is.
        ExternalDropEvent::LateDrop { data, extra, .. } => {
            let data = drop_data(&data, extra);
            if data.kind().is_some() {
                target.queue.push(DropEvent::Drop(data));
                // Handling the drop took the overlay away: the drag still over the window gets it back.
                if let Some(kind) = target.data.borrow().as_ref().and_then(DropData::kind) {
                    target.queue.push(DropEvent::Enter(kind));
                }
            }
        }
    }
}

/// The platform's handle of `window`, which the drop hook and the file drag (`linux_drag`) name it by.
pub(super) fn drop_window(window: &Window) -> Option<DropWindow> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(h) => Some(DropWindow::X11(h.window.get())),
        RawWindowHandle::Xlib(h) => Some(DropWindow::X11(h.window as u32)),
        RawWindowHandle::Wayland(h) => Some(DropWindow::Wayland(h.surface.as_ptr() as usize)),
        _ => None,
    }
}

pub fn register_drop_target(window: &Window, cx: &mut App, on_event: Box<dyn Fn(DropEvent, &mut App)>) -> bool {
    let Some(key) = drop_window(window) else { return false };
    if !INSTALLED.replace(true) {
        // Only the windows with a target take text: a drag over another window (a settings window) is refused.
        let has_target = |w| TARGETS.with_borrow(|t| t.contains_key(&w));
        let types = |types: &[&str]| types.iter().map(|t| t.to_string()).collect();
        external_drop::set_handler_with_extra(types(&TEXT_TYPES), types(&IMAGE_TYPES), has_target, on_drag);
        // A closed window's target goes, which ends its task. Its X window id may be given to a new window later.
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
    let target = Rc::new(Target { window: window.window_handle().window_id(), queue: queue.clone(), data: RefCell::new(None) });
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
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn dragged_text_is_utf8_up_to_the_first_nul() {
        assert_eq!(text_from_utf8("héllo ✓".as_bytes()), "héllo ✓");
        assert_eq!(text_from_utf8(b"abc\0def"), "abc");
        assert_eq!(text_from_utf8(b""), "");
        assert_eq!(text_from_utf8(b"a\xffb"), "a\u{fffd}b");
    }

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(3, 2, image::Rgb([200, 10, 30]))).write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_dragged_png_or_jpeg_uploads_before_the_text() {
        for (mime_type, format) in [("image/png", image::ImageFormat::Png), ("image/jpeg", image::ImageFormat::Jpeg)] {
            let data = drop_data(b"https://example.com/a", Some((mime_type.into(), encoded(format))));
            assert_eq!(data.kind(), Some(DropKind::Text));
            let Some(DropUpload::Image { bitmap, or_text }) = data.into_upload() else { panic!("{mime_type}: no image") };
            assert_eq!(bitmap.format, BitmapFormat::Encoded);
            assert_eq!(bitmap.decode().map(|i| i.dimensions()), Some((3, 2)), "{mime_type}");
            assert_eq!(or_text.as_deref(), Some("https://example.com/a"));
        }
    }

    #[test]
    fn without_an_image_the_text_uploads() {
        assert_eq!(drop_data(b"hello", None).into_upload(), Some(DropUpload::Text("hello".into())));
    }

    #[test]
    fn an_image_that_does_not_decode_uploads_the_text() {
        let data = drop_data(b"hello", Some(("image/png".into(), b"not a png".to_vec())));
        let Some(DropUpload::Image { bitmap, or_text }) = data.into_upload() else { panic!("no image") };
        assert_eq!((bitmap.decode(), or_text.as_deref()), (None, Some("hello")));
    }

    /// What `target`'s window has not handled yet.
    fn queued(queue: &Queue) -> Vec<DropEvent> {
        let mut cx = Context::from_waker(Waker::noop());
        std::iter::from_fn(|| match pin!(queue.next()).poll(&mut cx) {
            Poll::Ready(event) => event,
            Poll::Pending => None,
        })
        .collect()
    }

    #[test]
    fn a_late_drop_is_delivered_and_the_newer_drag_stays() {
        let window = DropWindow::X11(7);
        let queue = Rc::new(Queue::default());
        let target = Rc::new(Target { window: WindowId::default(), queue: queue.clone(), data: RefCell::new(None) });
        TARGETS.with_borrow_mut(|t| t.insert(window, target));
        let position = Default::default();
        let late =
            |text: &str| ExternalDropEvent::LateDrop { position, mime_type: "text/plain".into(), data: text.into(), extra: None };
        let dropped = |text: &str| DropEvent::Drop(drop_data(text.as_bytes(), None));

        // With no newer drag taken yet, the drop alone.
        on_drag(window, late("old"));
        assert_eq!(queued(&queue), [dropped("old")]);

        let entered = ExternalDropEvent::Entered { position, mime_type: "text/plain".into(), data: b"new".to_vec(), extra: None };
        on_drag(window, entered);
        assert_eq!(queued(&queue), [DropEvent::Enter(DropKind::Text)]);
        // The window hears the old drop, then that the newer drag is still there, and later gets its drop.
        on_drag(window, late("old"));
        assert_eq!(queued(&queue), [dropped("old"), DropEvent::Enter(DropKind::Text)]);
        on_drag(window, ExternalDropEvent::Dropped { position });
        assert_eq!(queued(&queue), [dropped("new")]);
        TARGETS.with_borrow_mut(|t| t.remove(&window));
    }

    #[test]
    fn an_image_with_no_text_is_not_taken() {
        assert_eq!(drop_data(b"", Some(("image/png".into(), encoded(image::ImageFormat::Png)))).kind(), None);
    }
}
