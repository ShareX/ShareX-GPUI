//! Files, bitmaps and text dropped on a window (`DragDrop.AllowDrop`, with `DataFormat.File`, `DataFormat.Bitmap` and
//! `DataFormat.Text`), for the windows that upload what is dropped on them (`UploadManager.DragDropUpload`): the main
//! window and the Actions toolbar.
//!
//! GPUI reports dropped files only. [`register`] puts ShareX's own drop target on a window where the system lets it
//! read the rest as well:
//!
//! - Windows: an OLE drop target in place of GPUI's (`sys/windows_drop.rs`). It reads the files (`CF_HDROP`, or virtual
//!   files), the bitmap (`image/png`, `PNG`, `CF_DIB`, `CF_DIBV5` or `CF_BITMAP`) and the text (`CF_UNICODETEXT`) of
//!   the drag, the formats Avalonia reads, and takes it as a copy when it has files or text. GPUI's own file drop
//!   events then no longer come for that window.
//! - X11 and Wayland: GPUI reads the drag in its own event loop (XDND and the Wayland data device) and reports files
//!   only. ShareX's copy of GPUI Fast's Linux platform (`gpui-fast-linux`, pinned in the root `Cargo.toml`) hands a drag
//!   with no local files to `sys/linux_drop.rs` when it offers text (`text/plain;charset=utf-8`, `UTF8_STRING` or
//!   `text/plain`), which reports it here with the image it carries as well (`image/png`, then `image/jpeg`, as Avalonia
//!   reads it on X11, #1255); files still come as GPUI's file drops, so the window keeps `on_drop::<ExternalPaths>` as
//!   well (#436).
//! - macOS: GPUI's `NSWindow` takes file names only. `sys/macos_drop.rs` gives the window a subclass that takes the
//!   drags with no file names as well, when they carry text (`public.utf8-plain-text`) or promise files (as a browser
//!   drags an image), and reports them here with their image (`public.png`, else `public.tiff`); files still come as
//!   GPUI's file drops, so the window keeps `on_drop::<ExternalPaths>` as well (#436).

use gpui::{Pixels, Point};
use std::cell::Cell;
use std::io::Cursor;
use std::path::PathBuf;

/// What a drop target reports to its window.
#[derive(Clone, Debug, PartialEq)]
pub enum DropEvent {
    /// A drag the window takes (files, or text that is not empty) came over it (`DragEnter` with the copy effect).
    Enter(DropKind),
    /// The drag left the window, or was cancelled (`DragLeave`).
    Leave,
    /// The drag was dropped on the window.
    Drop(DropData),
    /// A file drag the window started itself ([`crate::file_drag`]) is over it, with the pointer in the window's
    /// coordinates (`DragEnter` and `DragOver` while `_thumbnailDragSource` is set): the main window shows its combine
    /// drop zones on the thumbnail under it. The window takes it only where it says so with [`accept_own_drag`].
    OwnOver(Point<Pixels>),
    /// The window's own file drag was dropped on it, at this point. What it carries is the window's own, so it is not
    /// read; `Leave` comes instead when the drag is cancelled or leaves the window.
    OwnDrop(Point<Pixels>),
}

thread_local! {
    static ACCEPT_OWN_DRAG: Cell<bool> = const { Cell::new(false) };
}

/// Whether the window takes its own file drag where the pointer is now, from its last [`DropEvent::OwnOver`]: the
/// cursor shows the copy effect then (`e.DragEffects = canCombine ? Copy : None`). It goes back to `false` once the drag
/// leaves or drops.
pub fn accept_own_drag(accept: bool) {
    ACCEPT_OWN_DRAG.set(accept);
}

/// [`accept_own_drag`], for the platform's drop target.
#[cfg(windows)]
pub(crate) fn own_drag_accepted() -> bool {
    ACCEPT_OWN_DRAG.get()
}

/// What a drag the window takes carries, for the main window's drop overlay (`UpdateDropOverlay`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropKind {
    /// Files: "Release to upload files".
    Files,
    /// Text and no files: "Release to upload text".
    Text,
}

/// What a drag carries that ShareX can upload.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropData {
    /// The dragged files and folders that exist (`TryGetFiles`, then `TryGetLocalPath`), as local paths.
    pub files: Vec<PathBuf>,
    /// The drag has files with no local path (`FileGroupDescriptorW` and `FileContents`, as a browser drags an image),
    /// which `TryGetFiles` lists but `DragDropUpload` cannot upload.
    pub virtual_files: bool,
    /// The dragged bitmap (`TryGetBitmap`), still encoded. Read only for the drop, and only when it has no files.
    pub bitmap: Option<DropBitmap>,
    /// The dragged text (`TryGetText`).
    pub text: Option<String>,
}

/// What `UploadManager.DragDropUpload` uploads for a drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropUpload {
    /// `UploadFile(files)`.
    Files(Vec<PathBuf>),
    /// `RunImageTask(bitmap)`. When the bitmap cannot be decoded (`TryGetBitmap` returns null), the text is uploaded
    /// instead, if the drag has any.
    Image { bitmap: DropBitmap, or_text: Option<String> },
    /// `UploadText(text, taskSettings, allowCustomText: true)`.
    Text(String),
}

impl DropData {
    /// `UpdateDropOverlay` and `UpdateDragState`: files (with or without a local path), else text that is not empty.
    /// A drag with only a bitmap is not taken.
    pub fn kind(&self) -> Option<DropKind> {
        if !self.files.is_empty() || self.virtual_files {
            Some(DropKind::Files)
        } else if self.text.as_deref().is_some_and(|t| !t.is_empty()) {
            Some(DropKind::Text)
        } else {
            None
        }
    }

    /// The window takes the drag (see [`DropData::kind`]).
    pub fn is_supported(&self) -> bool {
        self.kind().is_some()
    }

    /// `UploadManager.DragDropUpload`: the local files when there are any, otherwise the bitmap, otherwise the text
    /// when it is not empty (`UploadText` returns on empty text).
    pub fn into_upload(self) -> Option<DropUpload> {
        let text = self.text.filter(|t| !t.is_empty());
        if !self.files.is_empty() {
            Some(DropUpload::Files(self.files))
        } else if let Some(bitmap) = self.bitmap {
            Some(DropUpload::Image { bitmap, or_text: text })
        } else {
            text.map(DropUpload::Text)
        }
    }
}

/// The bitmap of a drag, as the drag carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropBitmap {
    pub format: BitmapFormat,
    pub bytes: Vec<u8>,
}

/// The format of a [`DropBitmap`], in the order Avalonia looks for them (`ClipboardFormatRegistry.ImageFormats`). Only
/// the first one the drag offers is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitmapFormat {
    /// `image/png` or `PNG`: an encoded image file, which Avalonia decodes whatever its format (`new Bitmap(stream)`).
    Encoded,
    /// `CF_DIB`, `CF_DIBV5`, or `CF_BITMAP` read as a 32-bit DIB: a packed DIB (`BITMAPINFOHEADER` or a later
    /// header, then the colour masks or table, then the pixels), drawn opaque as Avalonia draws it
    /// (`AlphaFormat.Opaque`).
    Dib,
}

/// The largest width or height of a dropped image (matches `sharex_core::clipboard_read::MAX_DIMENSION`).
const MAX_DROP_DIMENSION: u32 = 65_535;
/// The most memory a decoded dropped image may take (matches `sharex_core::clipboard_read::MAX_ALLOC`).
const MAX_DROP_ALLOC: u64 = 512 * 1024 * 1024;

impl DropBitmap {
    /// The bitmap's pixels, or `None` when they cannot be read (`TryGetBitmap` returns null).
    pub fn decode(&self) -> Option<image::RgbaImage> {
        match self.format {
            BitmapFormat::Encoded => {
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(MAX_DROP_DIMENSION);
                limits.max_image_height = Some(MAX_DROP_DIMENSION);
                limits.max_alloc = Some(MAX_DROP_ALLOC);
                let mut reader = image::ImageReader::new(Cursor::new(&self.bytes)).with_guessed_format().ok()?;
                reader.limits(limits);
                let decoded = reader.decode().ok()?;
                let (w, h) = (decoded.width(), decoded.height());
                if w == 0 || h == 0 || u64::from(w) * u64::from(h) * 4 > MAX_DROP_ALLOC {
                    return None;
                }
                Some(decoded.into_rgba8())
            }
            BitmapFormat::Dib => decode_dib(&self.bytes),
        }
    }
}

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const INFO_HEADER: usize = 40;

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Where the pixels of a packed DIB start, or `None` for one Avalonia does not read (`TryGetDibPixelDataOffset`):
/// a short or broken header, a top-down or empty bitmap, a compression other than `BI_RGB` (1, 4, 8, 16, 24 or 32 bits)
/// or `BI_BITFIELDS` (16 or 32 bits), more colours than the bit depth has, or pixels that do not fit.
///
/// The offset is the one GDI uses: the colour masks follow only a 40-byte header (later headers hold them), and a
/// colour table follows when the header counts one. Avalonia adds the masks after any header and skips a colour table
/// above 8 bits, which misreads those rare DIBs (D031).
pub fn dib_pixel_offset(data: &[u8]) -> Option<usize> {
    if data.len() < INFO_HEADER {
        return None;
    }
    let size = u32_at(data, 0) as usize;
    let width = u32_at(data, 4) as i32;
    let height = u32_at(data, 8) as i32;
    let planes = u16_at(data, 12);
    let bits = u16_at(data, 14);
    let compression = u32_at(data, 16);
    let colors = u32_at(data, 32);
    if size < INFO_HEADER || size > data.len() || width <= 0 || height <= 0 || planes != 1 {
        return None;
    }
    let supported = match compression {
        BI_RGB => matches!(bits, 1 | 4 | 8 | 16 | 24 | 32),
        BI_BITFIELDS => matches!(bits, 16 | 32),
        _ => false,
    };
    if !supported || (bits <= 8 && colors > 1 << bits) {
        return None;
    }
    if width as i64 * 4 * height as i64 > i32::MAX as i64 {
        return None;
    }
    let masks = if compression == BI_BITFIELDS && size == INFO_HEADER { 12 } else { 0 };
    let table = if bits <= 8 && colors == 0 { 1u64 << bits } else { colors as u64 } * 4;
    let offset = size as u64 + masks + table;
    let stride = (width as u64 * bits as u64).div_ceil(32) * 4;
    if offset + stride * height as u64 > data.len() as u64 {
        return None;
    }
    Some(offset as usize)
}

/// A packed DIB's pixels, opaque (see [`BitmapFormat::Dib`]).
fn decode_dib(data: &[u8]) -> Option<image::RgbaImage> {
    let offset = dib_pixel_offset(data)?;
    // A BMP file is the packed DIB after a 14-byte file header that says where the pixels start.
    let mut file = Vec::with_capacity(14 + data.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&((14 + data.len()) as u32).to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&((14 + offset) as u32).to_le_bytes());
    file.extend_from_slice(data);
    let decoded = image::load_from_memory_with_format(&file, image::ImageFormat::Bmp).ok()?;
    let mut image = decoded.into_rgba8();
    for pixel in image.pixels_mut() {
        pixel.0[3] = 255;
    }
    Some(image)
}

/// The text of a `CF_UNICODETEXT` buffer: UTF-16 up to the first NUL, or the whole buffer when it has none.
pub fn text_from_utf16(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The number of files a `FileGroupDescriptorW` buffer lists (`cItems`), or 0 when the buffer is too short for them
/// (`OleVirtualFileData.ReadDescriptors`). A `FILEDESCRIPTORW` is 592 bytes.
pub fn virtual_file_count(descriptor: &[u8]) -> usize {
    const FILE_DESCRIPTOR: u64 = 592;
    if descriptor.len() < 4 {
        return 0;
    }
    let count = u32_at(descriptor, 0) as u64;
    if count > i32::MAX as u64 || 4 + count * FILE_DESCRIPTOR > descriptor.len() as u64 {
        return 0;
    }
    count as usize
}

/// Takes the drops on `window`, files, bitmaps and text, where the system lets ShareX read more than files (see the
/// module docs). `on_event` runs on the UI thread, after the system's drag call has returned. Returns `false` when it
/// cannot, and the window keeps GPUI's file drops (`on_drop::<ExternalPaths>`). On X11, Wayland and macOS it takes text
/// (and on macOS promised files) only, and files still come as GPUI's file drops.
///
/// A file drag that the window itself started ([`crate::file_drag`]) is not taken as an upload, as `UpdateDropOverlay`
/// refuses it while `_thumbnailDragSource` is set; the window hears of it with [`DropEvent::OwnOver`] and
/// [`DropEvent::OwnDrop`] instead (Windows only; elsewhere its own drag comes back as a GPUI file drop).
pub fn register(window: &gpui::Window, cx: &mut gpui::App, on_event: impl Fn(DropEvent, &mut gpui::App) + 'static) -> bool {
    crate::sys::register_drop_target(window, cx, Box::new(on_event))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(files: &[&str], text: Option<&str>) -> DropData {
        DropData { files: files.iter().map(PathBuf::from).collect(), text: text.map(str::to_string), ..Default::default() }
    }

    fn png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(pixel));
        let mut bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    fn bitmap(format: BitmapFormat, bytes: Vec<u8>) -> DropBitmap {
        DropBitmap { format, bytes }
    }

    /// A packed DIB with a 40-byte header.
    fn dib(width: i32, height: i32, bits: u16, compression: u32, colors: u32, rest: &[u8]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&width.to_le_bytes());
        d.extend_from_slice(&height.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&bits.to_le_bytes());
        d.extend_from_slice(&compression.to_le_bytes());
        d.extend_from_slice(&[0; 12]);
        d.extend_from_slice(&colors.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(rest);
        d
    }

    #[test]
    fn files_or_text_make_a_drag_one_the_window_takes() {
        assert_eq!(data(&["C:\\a.png"], None).kind(), Some(DropKind::Files));
        assert_eq!(data(&[], Some("hello")).kind(), Some(DropKind::Text));
        assert_eq!(data(&["C:\\a.png"], Some("hi")).kind(), Some(DropKind::Files));
        // `!string.IsNullOrEmpty(e.DataTransfer.TryGetText())`.
        assert!(!data(&[], Some("")).is_supported());
        assert!(!data(&[], None).is_supported());
        // Whitespace is text.
        assert_eq!(data(&[], Some(" ")).kind(), Some(DropKind::Text));
        // Virtual files count as files, a bitmap alone does not count.
        assert_eq!(DropData { virtual_files: true, text: Some("x".into()), ..Default::default() }.kind(), Some(DropKind::Files));
        assert!(!DropData { bitmap: Some(bitmap(BitmapFormat::Encoded, png(1, 1, [0; 4]))), ..Default::default() }.is_supported());
    }

    #[test]
    fn files_win_over_the_bitmap_and_the_bitmap_over_text() {
        let b = bitmap(BitmapFormat::Encoded, vec![1, 2, 3]);
        let mut d = data(&["C:\\a.png", "C:\\b.txt"], Some("x"));
        d.bitmap = Some(b.clone());
        assert_eq!(d.into_upload(), Some(DropUpload::Files(vec!["C:\\a.png".into(), "C:\\b.txt".into()])));
        let mut d = data(&[], Some("http://example.com/a.png"));
        d.bitmap = Some(b.clone());
        d.virtual_files = true;
        assert_eq!(d.into_upload(), Some(DropUpload::Image { bitmap: b.clone(), or_text: Some("http://example.com/a.png".into()) }));
        let mut d = data(&[], Some(""));
        d.bitmap = Some(b.clone());
        assert_eq!(d.into_upload(), Some(DropUpload::Image { bitmap: b, or_text: None }));
    }

    #[test]
    fn text_uploads_as_it_is_and_empty_text_uploads_nothing() {
        assert_eq!(data(&[], Some("some text\r\nline 2")).into_upload(), Some(DropUpload::Text("some text\r\nline 2".into())));
        assert_eq!(data(&[], Some("  ")).into_upload(), Some(DropUpload::Text("  ".into())));
        assert_eq!(data(&[], Some("")).into_upload(), None);
        assert_eq!(data(&[], None).into_upload(), None);
        // Virtual files alone have nothing to upload.
        assert_eq!(DropData { virtual_files: true, ..Default::default() }.into_upload(), None);
    }

    #[test]
    fn unicode_text_stops_at_the_first_nul() {
        let mut units: Vec<u16> = "héllo ✓".encode_utf16().collect();
        assert_eq!(text_from_utf16(&units), "héllo ✓");
        units.extend([0, 'x' as u16, 0]);
        assert_eq!(text_from_utf16(&units), "héllo ✓");
        assert_eq!(text_from_utf16(&[0]), "");
        assert_eq!(text_from_utf16(&[]), "");
    }

    #[test]
    fn an_encoded_bitmap_keeps_its_alpha() {
        let image = bitmap(BitmapFormat::Encoded, png(3, 2, [10, 20, 30, 128])).decode().unwrap();
        assert_eq!(image.dimensions(), (3, 2));
        assert_eq!(image.get_pixel(2, 1).0, [10, 20, 30, 128]);
        assert_eq!(bitmap(BitmapFormat::Encoded, b"not an image".to_vec()).decode(), None);
        assert_eq!(bitmap(BitmapFormat::Encoded, Vec::new()).decode(), None);
    }

    #[test]
    fn an_encoded_bitmap_over_the_dimension_or_rgba_limit_is_rejected() {
        // Wider than the limit: rejected from the PNG header.
        let wide = png(MAX_DROP_DIMENSION + 1, 1, [1, 2, 3, 255]);
        assert_eq!(bitmap(BitmapFormat::Encoded, wide).decode(), None);

        // 16,384 x 16,384 grayscale PNG header (within max_image_width/height, but RGBA would be 1 GiB > 512 MiB).
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&16_384u32.to_be_bytes());
        ihdr.extend_from_slice(&16_384u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale
        let crc = |chunk_type: &[u8; 4], data: &[u8]| -> u32 {
            let mut c = 0xffff_ffffu32;
            for &b in chunk_type.iter().chain(data.iter()) {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
                }
            }
            !c
        };
        let mut bomb = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bomb.extend_from_slice(&(ihdr.len() as u32).to_be_bytes());
        bomb.extend_from_slice(b"IHDR");
        bomb.extend_from_slice(&ihdr);
        bomb.extend_from_slice(&crc(b"IHDR", &ihdr).to_be_bytes());
        assert_eq!(bitmap(BitmapFormat::Encoded, bomb).decode(), None);
    }

    #[test]
    fn a_32_bit_dib_is_bottom_up_and_drawn_opaque() {
        // 2 x 2, BGRA rows from the bottom: the bottom row first.
        let pixels = [1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 128];
        let image = bitmap(BitmapFormat::Dib, dib(2, 2, 32, BI_RGB, 0, &pixels)).decode().unwrap();
        assert_eq!(image.dimensions(), (2, 2));
        assert_eq!(image.get_pixel(0, 1).0, [3, 2, 1, 255]);
        assert_eq!(image.get_pixel(1, 1).0, [6, 5, 4, 255]);
        assert_eq!(image.get_pixel(0, 0).0, [9, 8, 7, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [12, 11, 10, 255]);
    }

    #[test]
    fn a_24_bit_dib_pads_its_rows() {
        // 1 x 2: each 3-byte row is padded to 4 bytes.
        let pixels = [1, 2, 3, 0, 4, 5, 6, 0];
        let image = bitmap(BitmapFormat::Dib, dib(1, 2, 24, BI_RGB, 0, &pixels)).decode().unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [6, 5, 4, 255]);
        assert_eq!(image.get_pixel(0, 1).0, [3, 2, 1, 255]);
    }

    #[test]
    fn a_dib_with_a_colour_table_or_masks() {
        // 8 bits with two colours: the table, then one padded row.
        let mut rest = vec![0, 0, 255, 0, 0, 255, 0, 0];
        rest.extend_from_slice(&[1, 0, 0, 0]);
        let image = bitmap(BitmapFormat::Dib, dib(2, 1, 8, BI_RGB, 2, &rest)).decode().unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0, 255, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 0, 0, 255]);
        // 32-bit bit fields after a 40-byte header: the three masks come first.
        let mut rest = Vec::new();
        for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff] {
            rest.extend_from_slice(&mask.to_le_bytes());
        }
        rest.extend_from_slice(&[30, 20, 10, 0]);
        assert_eq!(dib_pixel_offset(&dib(1, 1, 32, BI_BITFIELDS, 0, &rest)), Some(52));
        let image = bitmap(BitmapFormat::Dib, dib(1, 1, 32, BI_BITFIELDS, 0, &rest)).decode().unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn a_dibv5_is_read_like_a_dib() {
        // `CF_DIBV5`: a 124-byte `BITMAPV5HEADER`, then the pixels. Its alpha is dropped like a DIB's.
        let mut d = dib(1, 1, 32, BI_RGB, 0, &[]);
        d[0..4].copy_from_slice(&124u32.to_le_bytes());
        d.resize(124, 0);
        d.extend_from_slice(&[30, 20, 10, 7]);
        assert_eq!(dib_pixel_offset(&d), Some(124));
        let image = bitmap(BitmapFormat::Dib, d).decode().unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn dibs_avalonia_does_not_read_are_refused() {
        let pixels = [0u8; 16];
        assert!(dib_pixel_offset(&dib(2, 2, 32, BI_RGB, 0, &pixels)).is_some());
        // Top-down, empty, or with pixels missing.
        assert_eq!(dib_pixel_offset(&dib(2, -2, 32, BI_RGB, 0, &pixels)), None);
        assert_eq!(dib_pixel_offset(&dib(0, 2, 32, BI_RGB, 0, &pixels)), None);
        assert_eq!(dib_pixel_offset(&dib(2, 2, 32, BI_RGB, 0, &pixels[..15])), None);
        // Run-length, JPEG or PNG compression, bit fields at 24 bits, and an odd bit depth.
        assert_eq!(dib_pixel_offset(&dib(2, 2, 8, 1, 0, &[0; 1100])), None);
        assert_eq!(dib_pixel_offset(&dib(2, 2, 0, 4, 0, &pixels)), None);
        assert_eq!(dib_pixel_offset(&dib(2, 2, 24, BI_BITFIELDS, 0, &[0; 40])), None);
        assert_eq!(dib_pixel_offset(&dib(2, 2, 2, BI_RGB, 0, &pixels)), None);
        // More colours than 4 bits have.
        assert_eq!(dib_pixel_offset(&dib(2, 2, 4, BI_RGB, 17, &[0; 200])), None);
        // Too short for a header, or a header bigger than the data.
        assert_eq!(dib_pixel_offset(&[0; 39]), None);
        let mut big = dib(1, 1, 32, BI_RGB, 0, &[0; 4]);
        big[0..4].copy_from_slice(&1000u32.to_le_bytes());
        assert_eq!(dib_pixel_offset(&big), None);
        assert_eq!(bitmap(BitmapFormat::Dib, dib(2, -2, 32, BI_RGB, 0, &pixels)).decode(), None);
    }

    #[test]
    fn a_dib_too_big_for_a_32_bit_buffer_is_refused() {
        assert_eq!(dib_pixel_offset(&dib(65536, 65536, 1, BI_RGB, 0, &[0; 8])), None);
    }

    #[test]
    fn virtual_files_are_counted_when_the_buffer_holds_them() {
        let mut d = 2u32.to_le_bytes().to_vec();
        d.resize(4 + 2 * 592, 0);
        assert_eq!(virtual_file_count(&d), 2);
        assert_eq!(virtual_file_count(&d[..4 + 592]), 0);
        assert_eq!(virtual_file_count(&[0, 0, 0, 0]), 0);
        assert_eq!(virtual_file_count(&[1, 0]), 0);
    }
}
