//! What the open and save dialogs on Linux ([`super::linux_open`], [`super::linux_save`]) share: the XDG desktop
//! portal's name for the ShareX window a dialog opens over, the portal's filter for a file type, and the local path of
//! the `file://` URI the portal answers with.

use crate::save_dialog::FileType;
use ashpd::desktop::file_chooser::FileFilter;
use ashpd::WindowIdentifier;
use gpui::AppContext as _;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// The portal's name for `owner` (the active ShareX window when the dialog was asked for), for the dialog to open over
/// it; `None` when there is no window or its surface can't be named, and the dialog opens on its own.
pub(super) async fn owner_identifier(owner: Option<gpui::AnyWindowHandle>, cx: &mut gpui::AsyncApp) -> Option<WindowIdentifier> {
    let (window, display) = owner.and_then(|w| cx.update_window(w, |_, window, _| raw_handles(window)).ok().flatten())?;
    identifier(window, display).await
}

/// The raw handles of a ShareX window, for the portal to open the dialog over it.
fn raw_handles(window: &gpui::Window) -> Option<(RawWindowHandle, Option<RawDisplayHandle>)> {
    // `Window` has a `window_handle` of its own (GPUI's handle), so the trait's is named.
    let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
    Some((handle, HasDisplayHandle::display_handle(window).ok().map(|d| d.as_raw())))
}

/// The portal's name for the window the dialog belongs to: the Wayland surface's exported handle, or the X11 window.
async fn identifier(window: RawWindowHandle, display: Option<RawDisplayHandle>) -> Option<WindowIdentifier> {
    match (window, display) {
        // SAFETY: the surface is the active window's, open now, and the display is GPUI's connection, which lives as
        // long as the app; the identifier only exports the surface while the request is sent.
        (RawWindowHandle::Wayland(w), Some(RawDisplayHandle::Wayland(d))) => unsafe {
            WindowIdentifier::from_wayland_raw(w.surface.as_ptr(), d.display.as_ptr()).await
        },
        (RawWindowHandle::Xlib(x), _) => Some(WindowIdentifier::from_xid(x.window)),
        (RawWindowHandle::Xcb(x), _) => Some(WindowIdentifier::from_xid(x.window.get().into())),
        _ => None,
    }
}

/// The portal's filter for a type: its name and a glob for each extension (`*.png`, or `*` for every file).
pub(super) fn filter(t: &FileType) -> FileFilter {
    t.extensions.iter().fold(FileFilter::new(&t.name), |f, e| f.glob(&glob(e)))
}

/// [`filter`] for files that are there already, whose extensions can be in capitals (`IMG_0001.JPG`): the portal takes
/// globs by their case, so each letter is written as `[pP]`.
pub(super) fn any_case_filter(t: &FileType) -> FileFilter {
    let any_case = |c: char| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { c.into() };
    t.extensions.iter().fold(FileFilter::new(&t.name), |f, e| f.glob(&glob(e).chars().map(any_case).collect::<String>()))
}

fn glob(extension: &str) -> String {
    let ext = extension.trim_start_matches('.');
    if ext == "*" || ext.is_empty() { "*".to_owned() } else { format!("*.{ext}") }
}

/// The local path of a `file://` URI (with no host or `localhost`), its `%XX` escapes decoded.
pub(super) fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let digit = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
            out.push((digit(i + 1)? * 16 + digit(i + 2)?) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_type_is_a_filter_with_a_glob_for_each_extension() {
        let jpeg = filter(&FileType::new("JPEG", &["jpg", ".jpeg"]));
        assert_eq!((jpeg.label(), jpeg.pattern_filters()), ("JPEG", vec!["*.jpg", "*.jpeg"]));
        let all = filter(&FileType::all("All files"));
        assert_eq!(all.pattern_filters(), vec!["*"]);
        let video = any_case_filter(&FileType::new("Video", &["mp4", ".MOV", "*"]));
        assert_eq!((video.label(), video.pattern_filters()), ("Video", vec!["*.[mM][pP]4", "*.[mM][oO][vV]", "*"]));
    }

    #[test]
    fn a_file_uri_is_a_local_path() {
        assert_eq!(file_uri_path("file:///home/me/shot%20one.png"), Some(PathBuf::from("/home/me/shot one.png")));
        assert_eq!(file_uri_path("file://localhost/tmp/a.webp"), Some(PathBuf::from("/tmp/a.webp")));
        assert_eq!(file_uri_path("file:///tmp/%C3%A9t%C3%A9.png"), Some(PathBuf::from("/tmp/été.png")));
        assert_eq!(file_uri_path("file://server/share/a.png"), None);
        assert_eq!(file_uri_path("https://example.com/a.png"), None);
        assert_eq!(file_uri_path("file:///tmp/bad%2"), None);
    }
}
