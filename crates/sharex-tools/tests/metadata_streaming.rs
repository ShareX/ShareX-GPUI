//! The Metadata reader and stripper on JPEG, PNG, GIF, BMP, ICO and WebP read headers and metadata and step over the
//! image data: a file with many megabytes of pixels is read and stripped while this thread's heap stays far below the
//! file's size (measured by a counting allocator), and cut-off or lying lengths stop the walk without a panic or a
//! large allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use sharex_tools::metadata::{self, MetadataValue};

mod common;

use common::{riff_chunk, temp_dir, tiff_with_make, value};

// ------------------------------------------------------------------ the allocator

/// Counts the bytes this thread has allocated and not freed, and the most it reached. Per thread, so tests running
/// at the same time do not count each other.
struct Counting;

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn track(delta: isize) {
    let _ = CURRENT.try_with(|c| {
        let now = c.get() + delta;
        c.set(now);
        let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
    });
}

// SAFETY: every call goes to the system allocator unchanged; the counters only observe it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout is passed on as it is.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            track(layout.size() as isize);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            track(layout.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator, which is the system's, with this layout.
        unsafe { System.dealloc(ptr, layout) };
        track(-(layout.size() as isize));
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            track(new_size as isize - layout.size() as isize);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most heap `f` used on this thread above what was in use when it started.
fn peak_heap<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let start = CURRENT.with(Cell::get);
    PEAK.with(|p| p.set(start));
    let r = f();
    let peak = PEAK.with(Cell::get) - start;
    (r, peak.max(0) as usize)
}

/// The heap a read or strip may use: the 64 KiB read and write buffers, the entries and some slack, far below the
/// image data in the large files.
const HEAP_LIMIT: usize = 1024 * 1024;

/// The image data in the large files.
const LARGE: usize = 16 * 1024 * 1024;

// ------------------------------------------------------------------ helpers

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

/// Reads `path`, checking the heap it took.
fn read_bounded(path: &Path) -> Vec<MetadataValue> {
    let (entries, peak) = peak_heap(|| metadata::read(path));
    let entries = entries.unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(peak < HEAP_LIMIT, "{}: reading took {peak} bytes of heap", path.display());
    entries
}

/// Strips `path`, checking the heap it took.
fn strip_bounded(path: &Path) -> Result<(), metadata::MetadataError> {
    let (r, peak) = peak_heap(|| metadata::strip(path));
    assert!(peak < HEAP_LIMIT, "{}: stripping took {peak} bytes of heap", path.display());
    r
}

/// Image data that looks like a scan or compressed stream: every byte value but 0xFF.
fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 255) as u8).collect()
}

fn zlib_compress(input: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(input).unwrap();
    z.finish().unwrap()
}

fn xmp_with_rating(rating: &str) -> Vec<u8> {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"{rating}\"/></rdf:RDF></x:xmpmeta>"
    )
    .into_bytes()
}

// ------------------------------------------------------------------ JPEG

fn jpeg_segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let mut d = vec![0xFF, marker];
    d.extend(((body.len() + 2) as u16).to_be_bytes());
    d.extend(body);
    d
}

/// (the file, the file with APP1, APP13 and the comment stripped). The scan holds stuffed bytes and restart markers.
fn jpeg(scan_len: usize) -> (Vec<u8>, Vec<u8>) {
    let app0 = jpeg_segment(0xE0, b"JFIF\0\x01\x02\x01\0\x48\0\x48\0\0");
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend(tiff_with_make("Canon"));
    let app1_exif = jpeg_segment(0xE1, &exif);
    let mut xmp = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    xmp.extend(xmp_with_rating("5"));
    let app1_xmp = jpeg_segment(0xE1, &xmp);
    // Photoshop 3.0 resource 0x0404 (IPTC): record 2, dataset 80 (By-line) = "Alice".
    let iptc = [0x1C, 2, 80, 0, 5, b'A', b'l', b'i', b'c', b'e'];
    let mut ps = b"Photoshop 3.0\08BIM\x04\x04\0\0".to_vec();
    ps.extend((iptc.len() as u32).to_be_bytes());
    ps.extend(iptc);
    let app13 = jpeg_segment(0xED, &ps);
    let app14 = jpeg_segment(0xEE, b"Adobe\0\x64\0\0\0\0\x01");
    let dqt = jpeg_segment(0xDB, &[0; 65]);
    let com = jpeg_segment(0xFE, b"hello");
    // 8 bits, 4 high, 8 wide, three components.
    let sof0 = jpeg_segment(0xC0, &[8, 0, 4, 0, 8, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    let sos = jpeg_segment(0xDA, &[3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let mut scan = payload(scan_len);
    for (i, at) in (0..scan.len().saturating_sub(2)).step_by(4096).enumerate() {
        let marker = if i % 2 == 0 { 0x00 } else { 0xD0 + (i / 2 % 8) as u8 };
        scan[at] = 0xFF;
        scan[at + 1] = marker;
    }
    let mut full = vec![0xFF, 0xD8];
    let mut stripped = full.clone();
    for (seg, keep) in [
        (&app0, true),
        (&app1_exif, false),
        (&app1_xmp, false),
        (&app13, false),
        (&app14, true),
        (&dqt, true),
        (&com, false),
        (&sof0, true),
        (&sos, true),
    ] {
        full.extend(seg);
        if keep {
            stripped.extend(seg);
        }
    }
    for d in [&mut full, &mut stripped] {
        d.extend(&scan);
        d.extend([0xFF, 0xD9]);
    }
    (full, stripped)
}

#[test]
fn a_large_jpeg_is_read_and_stripped_without_loading_the_scan() {
    let dir = temp_dir("jpeg");
    let (full, stripped) = jpeg(LARGE);
    let path = write(&dir, "a.jpg", &full);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "JPEG", "Image Size"), Some("8 x 4"));
    assert_eq!(value(&entries, "JPEG", "Encoding Process"), Some("Baseline DCT, Huffman coding"));
    assert_eq!(value(&entries, "JFIF", "JFIF Version"), Some("1.02"));
    assert_eq!(value(&entries, "Adobe", "Color Transform"), Some("YCbCr"));
    assert_eq!(value(&entries, "JPEG", "Comment"), Some("hello"));
    assert_eq!(value(&entries, "EXIF", "Make"), Some("Canon"));
    assert_eq!(value(&entries, "XMP", "XMP Rating"), Some("5"));
    assert_eq!(value(&entries, "IPTC", "By-line"), Some("Alice"));
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped, "only APP1, APP13 and the comment are gone");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "permissions are kept");
    }
    let after = read_bounded(&path);
    assert_eq!(value(&after, "EXIF", "Make"), None);
    assert_eq!(value(&after, "XMP", "XMP Rating"), None);
    assert_eq!(value(&after, "IPTC", "By-line"), None);
    assert_eq!(value(&after, "JPEG", "Comment"), None);
    assert_eq!(value(&after, "Adobe", "Color Transform"), Some("YCbCr"));
    assert_eq!(value(&after, "JPEG", "Image Size"), Some("8 x 4"));
    // Nothing is left to strip: the file stays as it is.
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped);
    assert_eq!(files_in(&dir), 1, "no temporary file is left");
}

// ------------------------------------------------------------------ PNG

fn png_chunk(ty: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut d = (body.len() as u32).to_be_bytes().to_vec();
    d.extend(ty);
    d.extend(body);
    // The CRC is copied, not checked.
    d.extend([0x12, 0x34, 0x56, 0x78]);
    d
}

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn png_ihdr() -> Vec<u8> {
    let mut ihdr = 8u32.to_be_bytes().to_vec();
    ihdr.extend(4u32.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    png_chunk(b"IHDR", &ihdr)
}

/// (the file, the file with the text, eXIf and tIME chunks stripped).
fn png(idat_len: usize) -> (Vec<u8>, Vec<u8>) {
    let ihdr = png_ihdr();
    let phys = png_chunk(b"pHYs", &[0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13, 1]);
    let text = png_chunk(b"tEXt", b"Comment\0hello");
    let mut ztxt_body = b"Author\0\0".to_vec();
    ztxt_body.extend(zlib_compress(b"Alice"));
    let ztxt = png_chunk(b"zTXt", &ztxt_body);
    let itxt = png_chunk(b"iTXt", b"Title\0\0\0en\0\0Greeting");
    let exif = png_chunk(b"eXIf", &tiff_with_make("Canon"));
    let half = idat_len / 2;
    let idat1 = png_chunk(b"IDAT", &payload(half));
    let idat2 = png_chunk(b"IDAT", &payload(idat_len - half));
    let time = png_chunk(b"tIME", &[0x07, 0xE8, 5, 6, 7, 8, 9]);
    let trailing_text = png_chunk(b"tEXt", b"Software\0ShareX");
    let iend = png_chunk(b"IEND", &[]);
    let mut full = PNG_SIGNATURE.to_vec();
    let mut stripped = full.clone();
    for (chunk, keep) in [
        (&ihdr, true),
        (&phys, true),
        (&text, false),
        (&ztxt, false),
        (&itxt, false),
        (&exif, false),
        (&idat1, true),
        (&idat2, true),
        (&time, false),
        (&trailing_text, false),
        (&iend, true),
    ] {
        full.extend(chunk);
        if keep {
            stripped.extend(chunk);
        }
    }
    (full, stripped)
}

#[test]
fn a_large_png_is_read_and_stripped_without_loading_its_image_data() {
    let dir = temp_dir("png");
    let (full, stripped) = png(LARGE);
    let path = write(&dir, "a.png", &full);
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "PNG", "Image Size"), Some("8 x 4"));
    assert_eq!(value(&entries, "PNG", "Color Type"), Some("Truecolor with alpha"));
    assert_eq!(value(&entries, "PNG", "Pixel Units"), Some("meters"));
    assert_eq!(value(&entries, "PNG Text", "Comment"), Some("hello"));
    assert_eq!(value(&entries, "PNG Text", "Author"), Some("Alice"));
    assert_eq!(value(&entries, "PNG Text", "Title (en)"), Some("Greeting"));
    assert_eq!(value(&entries, "EXIF", "Make"), Some("Canon"));
    assert_eq!(value(&entries, "PNG", "Modification Time"), Some("2024-05-06 07:08:09.000 Z"), "chunks after IDAT are read");
    assert_eq!(value(&entries, "PNG Text", "Software"), Some("ShareX"));
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped, "only the text, eXIf and tIME chunks are gone");
    let after = read_bounded(&path);
    assert_eq!(value(&after, "PNG Text", "Comment"), None);
    assert_eq!(value(&after, "PNG Text", "Author"), None);
    assert_eq!(value(&after, "PNG Text", "Title (en)"), None);
    assert_eq!(value(&after, "PNG Text", "Software"), None);
    assert_eq!(value(&after, "EXIF", "Make"), None);
    assert_eq!(value(&after, "PNG", "Modification Time"), None);
    assert_eq!(value(&after, "PNG", "Image Size"), Some("8 x 4"));
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped);
    assert_eq!(files_in(&dir), 1, "no temporary file is left");
}

// ------------------------------------------------------------------ GIF

fn gif_sub_blocks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for block in data.chunks(255) {
        out.push(block.len() as u8);
        out.extend(block);
    }
    out.push(0);
    out
}

/// (the file, the file with comments, plain text and XMP stripped). Two frames share `data_len` bytes of sub-blocks.
fn gif(data_len: usize) -> (Vec<u8>, Vec<u8>) {
    let mut head = b"GIF89a".to_vec();
    // 8 x 4, a two-colour global table.
    head.extend([8, 0, 4, 0, 0x80, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF]);
    let mut netscape = vec![0x21, 0xFF, 11];
    netscape.extend(b"NETSCAPE2.0");
    netscape.extend([3, 1, 0, 0, 0]);
    let mut xmp = vec![0x21, 0xFF, 11];
    xmp.extend(b"XMP DataXMP");
    xmp.extend(gif_sub_blocks(&xmp_with_rating("4")));
    let mut custom_app = vec![0x21, 0xFF, 11];
    custom_app.extend(b"CUSTOMAP1.0");
    custom_app.extend(gif_sub_blocks(&payload(1024)));
    let comment = [&[0x21, 0xFE, 5][..], b"hello", &[0]].concat();
    let plain_text = [0x21, 0x01, 3, 1, 2, 3, 0].to_vec();
    let gce = [0x21, 0xF9, 4, 0, 25, 0, 0, 0].to_vec();
    let half = data_len / 2;
    let mut frame1 = vec![0x2C, 0, 0, 0, 0, 8, 0, 4, 0, 0, 2];
    frame1.extend(gif_sub_blocks(&payload(half)));
    // Second frame with a two-colour local table.
    let mut frame2 = vec![0x2C, 0, 0, 0, 0, 8, 0, 4, 0, 0x80, 0, 0, 0, 0xFF, 0, 0, 2];
    frame2.extend(gif_sub_blocks(&payload(data_len - half)));
    let mut full = head.clone();
    let mut stripped = head;
    for (part, keep) in [
        (&netscape, true),
        (&xmp, false),
        (&custom_app, true),
        (&comment, false),
        (&plain_text, false),
        (&gce, true),
        (&frame1, true),
        (&gce, true),
        (&frame2, true),
    ] {
        full.extend(part);
        if keep {
            stripped.extend(part);
        }
    }
    full.push(0x3B);
    stripped.push(0x3B);
    (full, stripped)
}

/// XMP as Adobe's applications write it into a GIF: the packet itself, then a 1, the bytes from 255 down to 0 and the
/// terminator, so that stepping over sub-blocks ends at the terminator from any byte of the text.
#[test]
fn a_gif_xmp_packet_is_read_and_stripped_whole() {
    let dir = temp_dir("gif-xmp");
    let (full, stripped) = gif(64);
    for rating in ["1", "10", "100", "a longer rating, to end in other places"] {
        let mut xmp = [&[0x21, 0xFF, 11][..], b"XMP DataXMP", &xmp_with_rating(rating), &[1]].concat();
        xmp.extend((0..=u8::MAX).rev());
        xmp.push(0);
        // After the header and its table of two colours.
        let file = [&full[..19], &xmp, &stripped[19..]].concat();
        let path = write(&dir, "a.gif", &file);
        assert_eq!(value(&read_bounded(&path), "XMP", "XMP Rating"), Some(rating));
        strip_bounded(&path).unwrap();
        assert!(std::fs::read(&path).unwrap() == stripped, "only the XMP is gone");
    }
}

#[test]
fn a_large_gif_is_read_and_stripped_a_sub_block_at_a_time() {
    let dir = temp_dir("gif");
    let (full, stripped) = gif(LARGE);
    let path = write(&dir, "a.gif", &full);
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "GIF", "Image Size"), Some("8 x 4"));
    assert_eq!(value(&entries, "GIF", "Global Color Table"), Some("2 colors"));
    assert_eq!(value(&entries, "GIF", "Animation Loop Count"), Some("Infinite"));
    assert_eq!(value(&entries, "GIF", "Application Extension"), Some("CUSTOMAP1.0"));
    assert_eq!(value(&entries, "XMP", "XMP Rating"), Some("4"));
    assert_eq!(value(&entries, "GIF", "Comment"), Some("hello"));
    assert_eq!(value(&entries, "GIF", "Frame Count"), Some("2"));
    assert_eq!(value(&entries, "GIF", "Duration"), Some("0:00.500"));
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped, "only XMP, plain text and the comment are gone");
    let after = read_bounded(&path);
    assert_eq!(value(&after, "GIF", "Comment"), None);
    assert_eq!(value(&after, "XMP", "XMP Rating"), None);
    assert_eq!(value(&after, "GIF", "Frame Count"), Some("2"));
    assert_eq!(value(&after, "GIF", "Duration"), Some("0:00.500"));
    strip_bounded(&path).unwrap();
    assert!(std::fs::read(&path).unwrap() == stripped);
    assert_eq!(files_in(&dir), 1, "no temporary file is left");
}

// ------------------------------------------------------------------ BMP and ICO

fn bmp(gap_len: usize, pixels_len: usize) -> Vec<u8> {
    let offset = 54 + gap_len;
    let mut d = b"BM".to_vec();
    d.extend(((offset + pixels_len) as u32).to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend((offset as u32).to_le_bytes());
    d.extend(40u32.to_le_bytes());
    d.extend(8i32.to_le_bytes());
    // Top-down: a negative height.
    d.extend((-4i32).to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(24u16.to_le_bytes());
    d.extend([0u8; 24]);
    d.extend(vec![0u8; gap_len]);
    d.extend(payload(pixels_len));
    d
}

fn ico(resource_type: u16, image_len: usize) -> Vec<u8> {
    let mut d = vec![0, 0];
    d.extend(resource_type.to_le_bytes());
    d.extend(2u16.to_le_bytes());
    let first = 6 + 2 * 16;
    for (i, size) in [16u8, 0].into_iter().enumerate() {
        d.extend([size, size, 0, 0, 1, 0, 32, 0]);
        d.extend((image_len as u32).to_le_bytes());
        d.extend(((first + i * image_len) as u32).to_le_bytes());
    }
    d.extend(payload(image_len * 2));
    d
}

#[test]
fn a_large_bmp_is_read_from_its_header_alone() {
    let dir = temp_dir("bmp");
    let path = write(&dir, "a.bmp", &bmp(1024, LARGE));
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "BMP", "DIB Header"), Some("BITMAPINFOHEADER"));
    assert_eq!(value(&entries, "BMP", "Image Size"), Some("8 x 4"));
    assert_eq!(value(&entries, "BMP", "Bits Per Pixel"), Some("24"));
    assert_eq!(value(&entries, "BMP", "Compression"), Some("Uncompressed"));
    assert_eq!(value(&entries, "BMP", "Image Data Offset"), Some("1078"));
    assert!(!metadata::can_strip(&path));
}

#[test]
fn a_large_icon_or_cursor_is_read_from_its_directory_alone() {
    let dir = temp_dir("ico");
    let path = write(&dir, "a.ico", &ico(1, LARGE / 2));
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "ICO", "Resource Type"), Some("Icon"));
    assert_eq!(value(&entries, "ICO", "Image Count"), Some("2"));
    let bytes = LARGE / 2;
    assert_eq!(value(&entries, "ICO", "Image 1"), Some(format!("16 x 16, 0 colors, 32 bpp, {bytes} bytes").as_str()));
    assert_eq!(value(&entries, "ICO", "Image 2"), Some(format!("256 x 256, 0 colors, 32 bpp, {bytes} bytes").as_str()));
    assert!(!metadata::can_strip(&path));

    let cur = write(&dir, "a.cur", &ico(2, 128));
    let cur_entries = read_bounded(&cur);
    assert_eq!(value(&cur_entries, "ICO", "Resource Type"), Some("Cursor"));
}

// ------------------------------------------------------------------ WebP

fn webp(image_len: usize) -> Vec<u8> {
    // VP8X: EXIF (0x08), XMP (0x04) and Animation (0x02) flags, a 16 x 8 canvas.
    let vp8x = riff_chunk(b"VP8X", &[0x0E, 0, 0, 0, 15, 0, 0, 7, 0, 0]);
    let anim = riff_chunk(b"ANIM", &[0, 0, 0, 0, 2, 0]);
    let half = image_len / 2;
    let anmf = riff_chunk(b"ANMF", &payload(half));
    // VP8L: signature, 14 bits of width - 1 and 14 of height - 1, then the image data.
    let mut vp8l = vec![0x2F];
    vp8l.extend((15u32 | (7 << 14)).to_le_bytes());
    vp8l.extend(payload(image_len - half));
    let mut body = b"WEBP".to_vec();
    body.extend(vp8x);
    body.extend(anim);
    body.extend(anmf);
    body.extend(riff_chunk(b"VP8L", &vp8l));
    body.extend(riff_chunk(b"EXIF", &tiff_with_make("Canon")));
    body.extend(riff_chunk(b"XMP ", &xmp_with_rating("3")));
    riff_chunk(b"RIFF", &body)
}

#[test]
fn a_large_webp_is_read_and_stripped_without_loading_its_image_data() {
    let dir = temp_dir("webp");
    let path = write(&dir, "a.webp", &webp(LARGE));
    let len = std::fs::metadata(&path).unwrap().len();
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "WebP", "Image Size"), Some("16 x 8"));
    assert_eq!(value(&entries, "WebP", "Compression"), Some("Lossless VP8L"));
    assert_eq!(value(&entries, "WebP", "Features"), Some("EXIF, XMP, Animation"));
    assert_eq!(value(&entries, "WebP", "Animation Loop Count"), Some("2"));
    assert_eq!(value(&entries, "WebP", "Animation Frames"), Some("1"));
    assert_eq!(value(&entries, "EXIF", "Make"), Some("Canon"), "chunks after the image data are read");
    assert_eq!(value(&entries, "XMP", "XMP Rating"), Some("3"));
    strip_bounded(&path).unwrap();
    let after = read_bounded(&path);
    assert_eq!(value(&after, "EXIF", "Make"), None);
    assert_eq!(value(&after, "XMP", "XMP Rating"), None);
    assert_eq!(value(&after, "WebP", "Features"), Some("Animation"));
    assert_eq!(value(&after, "WebP", "Image Size"), Some("16 x 8"));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);

    // Lossy VP8 header prefix as well.
    let mut vp8 = vec![0, 0, 0, 0x9D, 0x01, 0x2A, 32, 0, 24, 0];
    vp8.extend(payload(4096));
    let mut lossy_body = b"WEBP".to_vec();
    lossy_body.extend(riff_chunk(b"VP8 ", &vp8));
    let lossy = write(&dir, "lossy.webp", &riff_chunk(b"RIFF", &lossy_body));
    let lossy_entries = read_bounded(&lossy);
    assert_eq!(value(&lossy_entries, "WebP", "Image Size"), Some("32 x 24"));
    assert_eq!(value(&lossy_entries, "WebP", "Compression"), Some("Lossy VP8"));
}

// ------------------------------------------------------------------ lying lengths and cut-off files

/// Strips a file that must fail, and checks it is left as it was with no temporary file beside it.
fn strip_fails_untouched(dir: &Path, path: &Path) {
    let before = std::fs::read(path).unwrap();
    let count = files_in(dir);
    assert!(strip_bounded(path).is_err(), "{}", path.display());
    assert!(std::fs::read(path).unwrap() == before, "{} is unchanged", path.display());
    assert_eq!(files_in(dir), count, "no temporary file is left");
}

#[test]
fn oversized_lengths_stop_the_walk_without_a_large_allocation() {
    let dir = temp_dir("oversized");

    // PNG: a text chunk claiming 2 GiB - 1 and one claiming 4 GiB - 1, after the header.
    for size in [i32::MAX as u32, u32::MAX] {
        let mut d = PNG_SIGNATURE.to_vec();
        d.extend(png_ihdr());
        d.extend(size.to_be_bytes());
        d.extend(b"tEXtComment\0hello");
        let path = write(&dir, "a.png", &d);
        let entries = read_bounded(&path);
        assert_eq!(value(&entries, "PNG", "Image Size"), Some("8 x 4"));
        assert_eq!(value(&entries, "PNG Text", "Comment"), None);
        strip_fails_untouched(&dir, &path);
    }

    // PNG: a small zTXt chunk whose zlib stream inflates past the 32 MiB cap is ignored.
    {
        let mut bomb = b"Bomb\0\0".to_vec();
        bomb.extend(zlib_compress(&vec![b'a'; 33 * 1024 * 1024]));
        let mut d = PNG_SIGNATURE.to_vec();
        d.extend(png_ihdr());
        d.extend(png_chunk(b"zTXt", &bomb));
        d.extend(png_chunk(b"tEXt", b"After\0kept"));
        d.extend(png_chunk(b"IEND", &[]));
        let path = write(&dir, "bomb.png", &d);
        let entries = metadata::read(&path).unwrap();
        assert_eq!(value(&entries, "PNG Text", "Bomb"), None);
        assert_eq!(value(&entries, "PNG Text", "After"), Some("kept"));
        std::fs::remove_file(path).unwrap();
    }

    // JPEG: segment lengths of 0, 1 (shorter than the two-byte length field itself) and 64 KiB past EOF.
    for len in [0u16, 1, u16::MAX] {
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xE1];
        d.extend(len.to_be_bytes());
        d.extend(b"Exif\0\0");
        let path = write(&dir, "a.jpg", &d);
        let entries = read_bounded(&path);
        assert_eq!(value(&entries, "File", "File Type"), Some("JPEG"));
        assert!(entries.iter().all(|e| e.group == "File" || e.group == "File System"));
        strip_fails_untouched(&dir, &path);
    }

    // GIF: a comment whose sub-block runs past the end of the file.
    let mut d = b"GIF89a".to_vec();
    d.extend([8, 0, 4, 0, 0, 0, 0]);
    d.extend([0x21, 0xFE, 200]);
    d.extend(b"hello");
    let path = write(&dir, "a.gif", &d);
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "GIF", "Comment"), Some("hello"));
    strip_fails_untouched(&dir, &path);

    // WebP: an EXIF chunk claiming u32::MAX (also exercises the odd-length padding addition).
    for size in [0xFFFF_FFF0u32, u32::MAX] {
        let mut body = b"WEBP".to_vec();
        body.extend(riff_chunk(b"VP8X", &[0x08, 0, 0, 0, 15, 0, 0, 7, 0, 0]));
        body.extend(b"EXIF");
        body.extend(size.to_le_bytes());
        body.extend(tiff_with_make("Canon"));
        let path = write(&dir, "a.webp", &riff_chunk(b"RIFF", &body));
        let entries = read_bounded(&path);
        assert_eq!(value(&entries, "WebP", "Image Size"), Some("16 x 8"));
        assert_eq!(value(&entries, "EXIF", "Make"), None);
        strip_fails_untouched(&dir, &path);
    }

    // ICO: 65,535 images claimed, one listed.
    let mut d = vec![0, 0, 1, 0, 0xFF, 0xFF];
    d.extend([16, 16, 0, 0, 1, 0, 32, 0, 4, 0, 0, 0, 22, 0, 0, 0, 1, 2, 3, 4]);
    let path = write(&dir, "a.ico", &d);
    let entries = read_bounded(&path);
    assert_eq!(value(&entries, "ICO", "Image Count"), Some("65535"));
    assert_eq!(value(&entries, "ICO", "Image 1"), Some("16 x 16, 0 colors, 32 bpp, 4 bytes"));
    assert_eq!(value(&entries, "ICO", "Image 2"), None);

    // BMP: shorter than its header, and a 12-byte BITMAPCOREHEADER.
    let path = write(&dir, "a.bmp", &bmp(0, 0)[..30]);
    let entries = read_bounded(&path);
    assert!(entries.iter().all(|e| e.group == "File" || e.group == "File System"));
    let mut core = b"BM".to_vec();
    core.extend(54u32.to_le_bytes());
    core.extend([0u8; 4]);
    core.extend(26u32.to_le_bytes());
    core.extend(12u32.to_le_bytes());
    core.extend([0u8; 36]);
    let core_path = write(&dir, "core.bmp", &core);
    assert_eq!(value(&read_bounded(&core_path), "BMP", "DIB Header"), Some("BITMAPCOREHEADER"));
}

/// Every cut of each format reads without a panic, and a strip either fails leaving the file as it was or succeeds,
/// never leaving a temporary file behind.
#[test]
fn every_cut_reads_and_strips_without_a_panic() {
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.jpg", jpeg(600).0),
        ("a.png", png(600).0),
        ("a.gif", gif(600).0),
        ("a.bmp", bmp(32, 64)),
        ("a.ico", ico(1, 64)),
        ("a.webp", webp(64)),
    ];
    std::thread::scope(|scope| {
        for (name, bytes) in files {
            scope.spawn(move || {
                let dir = temp_dir(&format!("cuts-{name}"));
                for cut in 1..bytes.len() {
                    let path = write(&dir, name, &bytes[..cut]);
                    read_bounded(&path);
                    let _ = strip_bounded(&path);
                    assert_eq!(files_in(&dir), 1, "{name} cut at {cut}");
                }
            });
        }
    });
}
