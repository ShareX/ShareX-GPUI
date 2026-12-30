//! The clipboard (`ClipboardHelpers`).
//!
//! One clipboard handle lives for the whole process. On Linux the copying process owns the clipboard contents and
//! serves them to other apps while its handle lives: a handle dropped right after `set` loses them, or hands them to
//! a clipboard manager that may not exist. On Wayland arboard uses the data-control protocol (wlr/ext), so Wayland
//! apps see the contents; without it they go through XWayland, which Wayland apps do not read.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The process's one clipboard handle, created on first use.
fn clipboard_lock() -> MutexGuard<'static, Option<arboard::Clipboard>> {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    CLIPBOARD.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner())
}

/// Lets go of the clipboard as ShareX closes. On X11 the copying program serves what it copied, so it would be gone with
/// ShareX: arboard gives it to the desktop's clipboard manager when its handle is dropped, which a static one never is.
pub fn hand_over() {
    drop(clipboard_lock().take());
}

/// How often and how long to wait for another program that holds the clipboard, for example a clipboard manager reading
/// the last copy. arboard itself gives up after 25 ms.
pub(crate) const RETRY_COUNT: u32 = 10;
pub(crate) const RETRY_DELAY: Duration = Duration::from_millis(50);

/// Runs `f` again while another program holds the clipboard.
fn while_occupied<T>(delay: Duration, mut f: impl FnMut() -> Result<T, arboard::Error>) -> Result<T, arboard::Error> {
    for _ in 0..RETRY_COUNT {
        match f() {
            Err(arboard::Error::ClipboardOccupied) => std::thread::sleep(delay),
            result => return result,
        }
    }
    f()
}

fn with_clipboard<T>(mut f: impl FnMut(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> anyhow::Result<T> {
    let mut guard = clipboard_lock();
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new()?);
    }
    let clipboard = guard.as_mut().expect("clipboard was just created");
    match while_occupied(RETRY_DELAY, || f(clipboard)) {
        Ok(v) => Ok(v),
        Err(e) => {
            // A broken connection (the display server restarted) is not retried here; the next call reconnects.
            *guard = None;
            Err(e.into())
        }
    }
}

/// `HelpersOptions.UseAlternativeClipboardCopyImage` (off by default).
static ALTERNATIVE_COPY_IMAGE: AtomicBool = AtomicBool::new(false);
/// `HelpersOptions.DefaultCopyImageFillBackground` (on by default).
static COPY_IMAGE_FILL_BACKGROUND: AtomicBool = AtomicBool::new(true);

/// Sets `HelpersOptions.UseAlternativeClipboardCopyImage` and `DefaultCopyImageFillBackground` from the application
/// settings.
pub fn set_copy_image_options(use_alternative: bool, fill_background: bool) {
    ALTERNATIVE_COPY_IMAGE.store(use_alternative, Ordering::Relaxed);
    COPY_IMAGE_FILL_BACKGROUND.store(fill_background, Ordering::Relaxed);
}

/// Whether `HelpersOptions.UseAlternativeClipboardCopyImage` is on, so a copied image also carries its file name.
pub fn uses_alternative_copy_image() -> bool {
    ALTERNATIVE_COPY_IMAGE.load(Ordering::Relaxed)
}

/// `CopyImage(img)`.
pub fn copy_image(image: &image::RgbaImage) -> anyhow::Result<()> {
    copy_image_named(image, None)
}

/// `CopyImage(img, fileName)`. On Windows the clipboard gets a `CF_DIB` (24 bit on white, or 32 bit with alpha when
/// the alternative copy is on and the background is not filled), the `PNG` format, and with the alternative copy an
/// `HTML Format` `<img>` of `file_name`, as `WindowsClipboard.SetImage` does. Elsewhere the image goes through the
/// system clipboard as an image.
pub fn copy_image_named(image: &image::RgbaImage, file_name: Option<&str>) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use image::ImageEncoder as _;
        let alternative = ALTERNATIVE_COPY_IMAGE.load(Ordering::Relaxed);
        let keep_alpha = alternative && !COPY_IMAGE_FILL_BACKGROUND.load(Ordering::Relaxed);
        // Both formats at once: this mostly runs on the UI thread, right after a capture.
        let (dib, png) = std::thread::scope(|scope| {
            let png = scope.spawn(|| {
                let mut png = Vec::new();
                image::codecs::png::PngEncoder::new(&mut png)
                    .write_image(image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgba8)
                    .map(|()| png)
            });
            let dib = if keep_alpha { alpha_dib(image) } else { opaque_dib(image) };
            (dib, png.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        });
        let png = png?;
        let html = image_html(file_name, alternative);
        // Held so this copy never runs while arboard's handle uses the clipboard.
        let _guard = clipboard_lock();
        crate::sys::set_clipboard_image_windows(&dib, &png, html.as_deref())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = file_name;
        with_clipboard(|c| {
            c.set_image(arboard::ImageData {
                width: image.width() as usize,
                height: image.height() as usize,
                bytes: image.as_raw().into(),
            })
        })
    }
}

/// `CreateImageHtml`: with the alternative copy, an `<img>` of the file's name in a `CF_HTML` fragment.
pub fn image_html(file_name: Option<&str>, use_alternative: bool) -> Option<String> {
    let name = file_name.filter(|n| use_alternative && !n.is_empty())?;
    Some(html_fragment(&format!("<img src=\"{name}\"/>")))
}

/// `CreateDib`'s default: the image filled onto white (`FillBackground`) as an opaque 24 bpp bottom-up DIB, the
/// BMP file `SaveBMP` writes without its 14-byte file header.
pub fn opaque_dib(image: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let stride = (w as usize * 3).div_ceil(4) * 4;
    let mut out = dib_header(w, h, 24, 0, (stride * h as usize) as u32, 3780);
    out.reserve(stride * h as usize);
    let mut row = vec![0u8; stride];
    for y in (0..h).rev() {
        for x in 0..w {
            let [r, g, b, a] = image.get_pixel(x, y).0;
            let over_white = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
            let i = x as usize * 3;
            row[i..i + 3].copy_from_slice(&[over_white(b), over_white(g), over_white(r)]);
        }
        out.extend_from_slice(&row);
    }
    out
}

/// `ClipboardHelpersEx.ConvertToDib`: a 32 bpp `BI_BITFIELDS` bottom-up DIB of premultiplied BGRA, its header
/// followed by the red, green and blue masks.
pub fn alpha_dib(image: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let row_bytes = w as usize * 4;
    let mut out = dib_header(w, h, 32, 3, (row_bytes * h as usize) as u32, 0);
    for mask in [0x00FF0000u32, 0x0000FF00, 0x000000FF] {
        out.extend_from_slice(&mask.to_le_bytes());
    }
    out.reserve(row_bytes * h as usize);
    for y in (0..h).rev() {
        for x in 0..w {
            let [r, g, b, a] = image.get_pixel(x, y).0;
            let premultiply = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            out.extend_from_slice(&[premultiply(b), premultiply(g), premultiply(r), a]);
        }
    }
    out
}

/// A `BITMAPINFOHEADER`.
fn dib_header(width: u32, height: u32, bit_count: u16, compression: u32, size_image: u32, pixels_per_meter: i32) -> Vec<u8> {
    let mut header = Vec::with_capacity(52);
    header.extend_from_slice(&40u32.to_le_bytes());
    header.extend_from_slice(&(width as i32).to_le_bytes());
    header.extend_from_slice(&(height as i32).to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&bit_count.to_le_bytes());
    header.extend_from_slice(&compression.to_le_bytes());
    header.extend_from_slice(&size_image.to_le_bytes());
    header.extend_from_slice(&pixels_per_meter.to_le_bytes());
    header.extend_from_slice(&pixels_per_meter.to_le_bytes());
    header.extend_from_slice(&[0; 8]);
    header
}

/// `GenerateHTMLFragment`: `html` with the `CF_HTML` header, whose offsets count bytes.
pub fn html_fragment(html: &str) -> String {
    let header = "Version:0.9\r\nStartHTML:<<<<<<<<<1\r\nEndHTML:<<<<<<<<<2\r\nStartFragment:<<<<<<<<<3\r\nEndFragment:<<<<<<<<<4\r\n";
    let (start_html, start_fragment, end_fragment, end_html) = ("<html>\r\n<body>\r\n", "<!--StartFragment-->", "<!--EndFragment-->", "\r\n</body>\r\n</html>");
    let start_html_at = header.len();
    let start_fragment_at = start_html_at + start_html.len() + start_fragment.len();
    let end_fragment_at = start_fragment_at + html.len();
    let end_html_at = end_fragment_at + end_fragment.len() + end_html.len();
    let header = header
        .replace("<<<<<<<<<1", &format!("{start_html_at:010}"))
        .replace("<<<<<<<<<2", &format!("{end_html_at:010}"))
        .replace("<<<<<<<<<3", &format!("{start_fragment_at:010}"))
        .replace("<<<<<<<<<4", &format!("{end_fragment_at:010}"));
    format!("{header}{start_html}{start_fragment}{html}{end_fragment}{end_html}")
}

/// `CopyText`: an empty text leaves the clipboard as it is.
pub fn copy_text(text: &str) -> anyhow::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    with_clipboard(|c| c.set_text(text.to_string()))
}

/// `ClipboardHelpers.Clear`.
pub fn clear() -> anyhow::Result<()> {
    with_clipboard(|c| c.clear())
}

pub fn copy_files(paths: &[&Path]) -> anyhow::Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    match crate::sys::copy_files(paths) {
        Ok(()) => return Ok(()),
        Err(e) => log::debug!("copying the files through arboard: {e:#}"),
    }
    with_clipboard(|c| c.set().file_list(paths))
}

pub fn copy_file(path: &Path) -> anyhow::Result<()> {
    copy_files(&[path])
}

/// `CopyTextFromFile`.
pub fn copy_text_from_file(path: &Path) -> anyhow::Result<()> {
    copy_text(&crate::files::read_text(path)?)
}

/// The image formats the clipboard is read in by MIME type, best first: arboard reads only PNG, so a JPEG or WebP
/// offer needs its own read.
const IMAGE_MIME_TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// The MIME type to read an image from among the `offered` ones: PNG, else JPEG, else WebP; `None` when the offer has
/// no image in one of those (matched without regard to case, as MIME types are).
pub fn pick_image_mime<I, S>(offered: I) -> Option<&'static str>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let offered: Vec<String> = offered.into_iter().map(|m| m.as_ref().trim().to_ascii_lowercase()).collect();
    IMAGE_MIME_TYPES.into_iter().find(|wanted| offered.iter().any(|m| m == wanted))
}

/// The clipboard's image, read by its image MIME type where the platform's clipboard offers one arboard cannot read
/// (a JPEG or WebP beside text, with no PNG or file list) or whose colour profile it drops (macOS). Wayland, through the
/// data-control protocol, and macOS only; `None` elsewhere, without the protocol, or without such an image. It blocks while the clipboard's owner writes the data,
/// so call it through [`crate::clipboard_read::read_bounded`], off the UI thread.
pub fn read_image_by_mime() -> Option<image::RgbaImage> {
    let bytes = crate::sys::read_clipboard_image_bytes()?;
    crate::clipboard_read::decode_limited(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> image::RgbaImage {
        // Opaque red, half-transparent green, transparent, on one row of 3 (9 bytes padded to 12 in 24 bpp).
        image::RgbaImage::from_raw(3, 1, vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0]).unwrap()
    }

    #[test]
    fn a_held_clipboard_is_tried_again_for_a_while() {
        use arboard::Error::{ClipboardOccupied, ContentNotAvailable};
        let run = |held: u32, then: fn() -> Result<u8, arboard::Error>| {
            let mut tries = 0;
            let result = while_occupied(Duration::ZERO, || {
                tries += 1;
                if tries <= held { Err(ClipboardOccupied) } else { then() }
            });
            (result, tries)
        };
        assert!(matches!(run(3, || Ok(7)), (Ok(7), 4)));
        // Another error is no reason to wait.
        assert!(matches!(run(0, || Err(ContentNotAvailable)), (Err(ContentNotAvailable), 1)));
        assert!(matches!(run(u32::MAX, || Ok(7)), (Err(ClipboardOccupied), t) if t == RETRY_COUNT + 1));
    }

    #[test]
    fn the_default_dib_is_24_bit_filled_onto_white() {
        let dib = opaque_dib(&image());
        assert_eq!(dib.len(), 40 + 12);
        assert_eq!(&dib[0..4], &40u32.to_le_bytes());
        assert_eq!(&dib[4..8], &3i32.to_le_bytes());
        assert_eq!(&dib[8..12], &1i32.to_le_bytes());
        assert_eq!(&dib[14..16], &24u16.to_le_bytes());
        assert_eq!(&dib[16..20], &0u32.to_le_bytes());
        assert_eq!(&dib[20..24], &12u32.to_le_bytes());
        assert_eq!(&dib[24..28], &3780i32.to_le_bytes());
        // BGR: red; green half over white; white; then the row's padding.
        assert_eq!(&dib[40..], &[0, 0, 255, 127, 255, 127, 255, 255, 255, 0, 0, 0]);
    }

    #[test]
    fn the_alternative_dib_is_32_bit_premultiplied_bitfields() {
        let dib = alpha_dib(&image());
        assert_eq!(dib.len(), 52 + 12);
        assert_eq!(&dib[14..16], &32u16.to_le_bytes());
        assert_eq!(&dib[16..20], &3u32.to_le_bytes());
        assert_eq!(&dib[40..52], &[0, 0, 0xFF, 0, 0, 0xFF, 0, 0, 0xFF, 0, 0, 0]);
        assert_eq!(&dib[52..], &[0, 0, 255, 255, 0, 128, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn rows_are_bottom_up() {
        let image = image::RgbaImage::from_raw(1, 2, vec![255, 255, 255, 255, 0, 0, 0, 255]).unwrap();
        assert_eq!(&opaque_dib(&image)[40..], &[0, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(&alpha_dib(&image)[52..], &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn html_fragment_offsets_point_at_the_markup() {
        let html = image_html(Some("a.png"), true).unwrap();
        let offset = |key: &str| {
            let at = html.find(key).unwrap() + key.len();
            html[at..at + 10].parse::<usize>().unwrap()
        };
        assert!(html[offset("StartHTML:")..].starts_with("<html>"));
        assert!(html[offset("StartFragment:")..].starts_with("<img src=\"a.png\"/>"));
        assert!(html[offset("EndFragment:")..].starts_with("<!--EndFragment-->"));
        assert_eq!(offset("EndHTML:"), html.len());
        assert_eq!(image_html(Some("a.png"), false), None);
        assert_eq!(image_html(None, true), None);
        assert_eq!(image_html(Some(""), true), None);
    }

    #[test]
    fn the_image_mime_is_png_then_jpeg_then_webp() {
        assert_eq!(pick_image_mime(["text/plain;charset=utf-8", "image/webp", "image/jpeg", "image/png"]), Some("image/png"));
        assert_eq!(pick_image_mime(["text/plain", "image/webp", "image/jpeg"]), Some("image/jpeg"));
        assert_eq!(pick_image_mime(["UTF8_STRING", "image/webp"]), Some("image/webp"));
        assert_eq!(pick_image_mime(["IMAGE/JPEG "]), Some("image/jpeg"));
    }

    #[test]
    fn an_offer_without_those_images_has_none() {
        assert_eq!(pick_image_mime(Vec::<String>::new()), None);
        assert_eq!(pick_image_mime(["text/plain", "text/uri-list", "image/gif", "image/bmp"]), None);
    }
}
