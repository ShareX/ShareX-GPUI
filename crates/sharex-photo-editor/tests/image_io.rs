//! Opening and saving flat images against the C# core: from the same pixels, C# wrote every format as
//! `tests/golden/io/cs_*`, decoded those and the Rust-written `io/rs_*` (`image_io.bin`), and dumped `FromBitmap`, the
//! open errors and the format list (`image_io.txt`).

mod common;

use std::fmt::Write;
use std::path::{Path, PathBuf};

use common::*;
use sharex_photo_editor::Color;
use sharex_photo_editor::image_io::{self, OpenError};

fn io_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/io")
}

/// The largest channel difference a decoded image may have from C#'s decode of the same file. JPEG decoders round
/// their inverse transforms and chroma upsampling differently (libjpeg-turbo in Skia, zune-jpeg here; measured: up
/// to 5 levels); every other format decodes exactly.
fn decode_tolerance(file: &str) -> u8 {
    if file.ends_with(".jpg") { 5 } else { 0 }
}

/// A file decodes here to the pixels C# decodes it to, for the files C# wrote and the files Rust wrote.
#[test]
fn images_decode_as_in_csharp() {
    let goldens = read_pixels("image_io.bin");
    let mut failures = Vec::new();
    let mut checked = 0;
    for (name, g) in goldens.iter().filter(|(n, _)| n.starts_with("decode/")) {
        let file = &name["decode/".len()..];
        let Some(decoded) = image_io::decode_image(&io_dir().join(file)) else {
            failures.push(format!("{file}: does not decode here"));
            continue;
        };
        checked += 1;
        if (decoded.width() as i32, decoded.height() as i32) != (g.width, g.height) {
            failures.push(format!("{file}: {}x{}, C# {}x{}", decoded.width(), decoded.height(), g.width, g.height));
            continue;
        }
        let d = diff(decoded.data(), &g.rgba);
        println!("{file}: max {} in {} channels", d.max, d.channels);
        if d.max > decode_tolerance(file) {
            failures.push(format!("{file}: max {} in {} channels", d.max, d.channels));
        }
    }
    // Every file both sides wrote, the two oriented JPEGs and the icon.
    assert_eq!(checked, image_files().len() * 2 + 3, "files decoded");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Both writers store the same pixels: C# decodes the file Rust wrote to what it decodes its own file to. Lossy WebP
/// goes through libwebp with Skia's settings, and JPEG through an encoder with libjpeg's quality scaling, colour
/// conversion and 4:2:0 chroma averaging, so both match exactly too.
#[test]
fn both_writers_store_the_same_pixels() {
    let goldens = read_pixels("image_io.bin");
    let get = |file: String| goldens.iter().find(|(n, _)| *n == format!("decode/{file}")).map(|(_, g)| g).unwrap_or_else(|| panic!("no golden for {file}"));
    let mut failures = Vec::new();
    for (name, _) in image_files() {
        let (cs, rs) = (get(format!("cs_{name}")), get(format!("rs_{name}")));
        assert_eq!((cs.width, cs.height), (rs.width, rs.height), "{name}");
        let d = diff(&rs.rgba, &cs.rgba);
        println!("{name}: max {} in {} channels", d.max, d.channels);
        if d.max > 0 {
            failures.push(format!("{name}: max {} in {} channels", d.max, d.channels));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("
"));
}

/// The sampling factors of a baseline JPEG's three components, from its SOF0 marker.
fn jpeg_sampling(bytes: &[u8]) -> Vec<u8> {
    let at = bytes.windows(2).position(|w| w == [0xFF, 0xC0]).expect("SOF0");
    (0..3).map(|i| bytes[at + 11 + i * 3]).collect()
}

/// JPEG is written with Skia's default 4:2:0 chroma subsampling, and WebP is lossy unless asked for lossless, as the
/// C# files are.
#[test]
fn jpeg_and_webp_are_written_as_csharp_writes_them() {
    let read = |file: &str| std::fs::read(io_dir().join(file)).unwrap();
    assert_eq!(jpeg_sampling(&read("cs_jpeg.jpg")), [0x22, 0x11, 0x11]);
    assert_eq!(jpeg_sampling(&read("rs_jpeg.jpg")), jpeg_sampling(&read("cs_jpeg.jpg")));
    let chunk = |bytes: &[u8], tag: &[u8]| bytes.windows(4).any(|w| w == tag);
    for side in ["cs", "rs"] {
        let lossy = read(&format!("{side}_lossy.webp"));
        assert!(chunk(&lossy, b"VP8 ") && !chunk(&lossy, b"VP8L"), "{side}_lossy.webp is lossy");
        assert!(chunk(&read(&format!("{side}_lossless.webp")), b"VP8L"), "{side}_lossless.webp is lossless");
    }
}

/// The encoders as they are now still write what C# reads back as its own files' pixels: each image saved again and
/// opened here, against C#'s decode of the file it wrote (JPEG within the decoders' difference, as C#'s own file).
#[test]
fn encoders_still_write_what_csharp_writes() {
    let goldens = read_pixels("image_io.bin");
    let dir = std::env::temp_dir().join(format!("photo-editor-encode-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    for (name, opaque) in image_files() {
        let translucent = pixmap(0, 12, 9);
        let source = if opaque { image_io::flatten_onto(&translucent, Color::rgb(30, 60, 90)) } else { translucent };
        let path = dir.join(name);
        image_io::save_bitmap(&source, &path, 90, name == "lossless.webp").expect(name);
        // The JPEG's tolerance would let 4:4:4 through; lossy WebP has none, so its pixels already show it is lossy.
        if name == "jpeg.jpg" {
            assert_eq!(jpeg_sampling(&std::fs::read(&path).unwrap()), [0x22, 0x11, 0x11], "{name} is 4:2:0");
        }
        let ours = image_io::decode_image(&path).expect(name);
        let cs = &goldens.iter().find(|(n, _)| *n == format!("decode/cs_{name}")).expect("golden").1;
        let d = diff(ours.data(), &cs.rgba);
        if d.max > decode_tolerance(name) {
            failures.push(format!("{name}: max {}", d.max));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{}", failures.join("
"));
}

/// Saving BMP or GIF into a folder that does not exist fails, as in C#, rather than making the folder.
#[test]
fn saving_into_a_missing_folder_fails() {
    let dir = std::env::temp_dir().join(format!("photo-editor-missing-{}", std::process::id())).join("nope");
    for name in ["a.bmp", "a.gif", "a.png"] {
        assert!(image_io::save_bitmap(&pixmap(0, 12, 9), &dir.join(name), 90, false).is_err(), "{name}");
    }
    assert!(!dir.exists());
}

/// `FlattenOnto` over an opaque and a translucent background.
#[test]
fn flatten_onto_matches_csharp() {
    let goldens = read_pixels("image_io.bin");
    for (background, hex) in [(Color::rgb(30, 60, 90), "1E3C5AFF"), (Color::rgba(200, 100, 50, 128), "C8643280")] {
        let flat = image_io::flatten_onto(&pixmap(0, 12, 9), background);
        let g = &goldens.iter().find(|(n, _)| *n == format!("flatten/{hex}")).expect("golden").1;
        assert_eq!(flat.data(), &g.rgba[..], "{hex}");
    }
}

/// The text dump C# wrote to `image_io.txt`.
fn produce() -> String {
    let mut s = String::new();
    for opaque in [false, true] {
        let translucent = pixmap(0, 12, 9);
        let source = if opaque { image_io::flatten_onto(&translucent, Color::rgb(30, 60, 90)) } else { translucent };
        let doc = image_io::from_bitmap(source, Some("Pic"));
        let l = &doc.root().children()[0];
        let active = doc.active_layer.and_then(|id| doc.find_layer(id)).map_or("-".into(), |l| format!("\"{}\"", l.name));
        writeln!(
            s,
            "from_bitmap opaque={} title={} layer=\"{}\" bg={} lockPos={} lockAlpha={} active={} res={} {}x{}",
            b(opaque),
            doc.title,
            l.name,
            b(l.is_background),
            b(l.lock_position),
            b(l.lock_transparency),
            active,
            doc.resolution,
            doc.width(),
            doc.height()
        )
        .unwrap();
    }
    let opened = image_io::open(&io_dir().join("cs_png.png")).expect("opening a PNG");
    writeln!(
        s,
        "open title={} path={} layer=\"{}\"",
        opened.title,
        opened.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        opened.root().children()[0].name
    )
    .unwrap();
    let scratch = std::env::temp_dir().join(format!("photo-editor-io-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(scratch.join("garbage.png"), "not an image").unwrap();
    std::fs::write(scratch.join("garbage.sxpe"), "not a zip").unwrap();
    {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(scratch.join("newer.sxpe")).unwrap());
        zip.start_file("document.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"{\"Version\": 2, \"Width\": 4, \"Height\": 4}").unwrap();
        zip.finish().unwrap();
    }
    for name in ["missing.png", "garbage.png", "garbage.sxpe", "newer.sxpe"] {
        let message = match image_io::open(&scratch.join(name)) {
            Ok(_) => "opened".to_string(),
            Err(e @ OpenError::NotFound(_)) => format!("not found: {e}"),
            Err(e) => e.to_string(),
        };
        writeln!(s, "error {name}: {message}").unwrap();
    }
    let _ = std::fs::remove_dir_all(&scratch);
    let corrupt = image_io::open(&io_dir().join("corrupt.sxpe")).err().map_or("opened".to_string(), |e| e.to_string());
    writeln!(s, "error corrupt.sxpe: {corrupt}").unwrap();
    for name in ["a.SXPE", "a.png", "a.JPG", "a.heic", "a.txt", "a", ".sxpe", "a.", "dir/.png", "a.png/", "a.sxpe/."] {
        writeln!(s, "kind {name} project={} supported={}", b(image_io::is_project(Path::new(name))), b(image_io::is_supported(Path::new(name)))).unwrap();
    }
    writeln!(s, "filter {}", image_io::build_open_filter()).unwrap();
    for f in image_io::formats() {
        writeln!(s, "format {} {} save={}", f.name, f.extensions.join(","), b(f.can_save)).unwrap();
    }
    s
}

#[test]
fn opening_and_the_format_list_match_csharp() {
    let expected = read_text("image_io.txt");
    let actual = produce();
    for (a, e) in actual.lines().zip(expected.lines()) {
        assert_eq!(a, e);
    }
    assert_eq!(actual.lines().count(), expected.lines().count(), "lines");
}

/// Saving a document flattens it for flat formats and keeps its layers for a project.
#[test]
fn saving_a_document_picks_the_format_by_extension() {
    let doc = image_io::from_bitmap(pixmap(0, 12, 9), Some("Pic"));
    let dir = std::env::temp_dir().join(format!("photo-editor-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a.png", "a.sxpe", "a.jpg", "a.unknown"] {
        let path = dir.join(name);
        image_io::save(&doc, &path, 90).expect(name);
        assert!(!dir.join(format!("{name}.tmp")).exists(), "{name}: the temporary file is left");
        // An unknown extension is written as PNG, which opens like any image (`Open` decodes by content).
        let opened = image_io::open(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((opened.width(), opened.height()), (12, 9), "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// TIFF saves on every platform here (C# saves it through GDI+, on Windows only), and opens to the
/// pixels C# opens its own TIFF of the same image to.
#[test]
fn tiff_saves_on_every_platform() {
    let source = pixmap(0, 12, 9);
    let path = std::env::temp_dir().join(format!("photo-editor-tiff-{}.tif", std::process::id()));
    image_io::save_bitmap(&source, &path, 90, false).expect("saving a TIFF");
    let back = image_io::decode_image(&path).expect("opening it");
    let _ = std::fs::remove_file(&path);
    let goldens = read_pixels("image_io.bin");
    let csharp = &goldens.iter().find(|(n, _)| n == "decode/cs_tiff.tif").expect("golden").1;
    assert_eq!(back.data(), &csharp.rgba[..]);
}

/// The fixtures written from C# for files it opens past a plain decoder (#754): palette TIFFs and PNGs to cut short.
fn open_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/open")
}

/// An image decodes here to C#'s pixels, or, where C# couldn't open it, fails to open with C#'s message.
fn check_outcome(path: &Path, outcome: &str, golden: Option<&Golden>, failures: &mut Vec<String>) {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let label = format!("{name} ({} bytes)", std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    if outcome != "opened" {
        match image_io::open(path) {
            Ok(_) => failures.push(format!("{label}: opens here, C# says {outcome}")),
            Err(e) if e.to_string() != outcome => failures.push(format!("{label}: {e}, C# says {outcome}")),
            Err(_) => {}
        }
        return;
    }
    let golden = golden.unwrap_or_else(|| panic!("no golden for {label}"));
    let Some(decoded) = image_io::decode_image(path) else {
        failures.push(format!("{label}: does not decode here"));
        return;
    };
    if (decoded.width() as i32, decoded.height() as i32) != (golden.width, golden.height) {
        failures.push(format!("{label}: {}x{}, C# {}x{}", decoded.width(), decoded.height(), golden.width, golden.height));
        return;
    }
    let d = diff(decoded.data(), &golden.rgba);
    if d.max > 0 {
        failures.push(format!("{label}: max {} in {} channels", d.max, d.channels));
    }
}

/// Palette TIFFs open as GDI+ opens them in C#: 1, 2, 4 and 8 bits, extra samples at 8 bits, GDI+'s own LZW files, and
/// the layouts it refuses fail with C#'s message.
///
/// The damaged PNGs (a wrong CRC, broken deflate data) open in C# on Windows only, through its GDI+ fallback after
/// Skia's codec reports an error; they still fail here (#930), and this checks they do.
#[test]
fn palette_tiffs_open_as_in_csharp() {
    let goldens = read_pixels("open.bin");
    let mut failures = Vec::new();
    let mut checked = 0;
    for line in read_text("open.txt").lines().filter_map(|l| l.strip_prefix("file ")) {
        let (file, outcome) = line.split_once(": ").expect("a file line");
        if file.starts_with("damaged_") {
            assert_eq!(outcome, "opened", "{file}: C# no longer opens it");
            assert!(image_io::decode_image(&open_dir().join(file)).is_none(), "{file}: opens here (#930)");
            continue;
        }
        let golden = goldens.iter().find(|(n, _)| *n == format!("file/{file}")).map(|(_, g)| g);
        check_outcome(&open_dir().join(file), outcome, golden, &mut failures);
        checked += 1;
    }
    assert!(checked >= 15, "{checked} palette TIFFs checked");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every prefix of each PNG opens as `SKCodec` opens it in C# (`IncompleteInput`): nothing before the first IDAT
/// chunk's header, then the rows read so far with the rest transparent, interlaced files as libpng displays them
/// progressively. Plain, opaque, palette, 16-bit, interlaced and compressed files.
///
/// One measured exception: zlib hands libpng every byte whose bits have arrived, where `png`'s inflater holds its
/// last symbols back until more input comes. So a compressed file cut on the very byte that completes a row shows
/// that row from the next byte on here; at that one length it opens as C# opens it one byte shorter (3 of the 274
/// lengths of `compressed.png`). The stored-block files never differ.
#[test]
fn cut_off_pngs_open_as_in_csharp() {
    let goldens = read_pixels("open.bin");
    let dir = std::env::temp_dir().join(format!("photo-editor-cut-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    let (mut checked, mut a_byte_late) = (0, 0);
    let mut previous: Option<(String, Option<&Golden>)> = None;
    for line in read_text("open.txt").lines().filter_map(|l| l.strip_prefix("cut ")) {
        let (head, outcome) = line.split_once(": ").expect("a cut line");
        let (file, range) = head.split_once(' ').expect("a file and its lengths");
        let (from, to) = range.split_once('-').expect("a range");
        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
        let bytes = std::fs::read(open_dir().join(file)).unwrap();
        let golden = goldens.iter().find(|(n, _)| *n == format!("cut/{file}/{from}")).map(|(_, g)| g);
        let path = dir.join(file);
        for n in from..=to {
            std::fs::write(&path, &bytes[..n]).unwrap();
            let mut found = Vec::new();
            check_outcome(&path, outcome, golden, &mut found);
            if !found.is_empty()
                && n == from
                && file == "compressed.png"
                && let Some((ref f, Some(before))) = previous
                && f == file
            {
                // The row this byte completes comes a byte later here: the image C# gives one byte shorter.
                let mut late = Vec::new();
                check_outcome(&path, "opened", Some(before), &mut late);
                if late.is_empty() {
                    a_byte_late += 1;
                    found.clear();
                }
            }
            failures.extend(found);
            checked += 1;
        }
        previous = Some((file.to_string(), golden));
    }
    println!("{a_byte_late} lengths show their last row a byte late");
    assert!(a_byte_late <= 3, "{a_byte_late} lengths show their last row a byte late, 3 measured");
    let _ = std::fs::remove_dir_all(&dir);
    println!("{checked} cut-off files");
    assert!(checked > 1000, "only {checked} cut-off files checked");
    assert!(failures.is_empty(), "{} of {checked}:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

/// The fixtures written from C# for BMP and GIF files cut short (#923).
fn cut_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/cut")
}

/// Every prefix of each BMP and GIF opens as `SKCodec` opens it in C# (`IncompleteInput`): nothing before the codec can
/// read the headers, then what it decoded with the rest transparent. BMP: 1, 4, 8, 16, 24 and 32 bits, bottom-up and
/// top-down, bit fields, an OS/2 header, a short colour table, RLE8 and RLE4 (pixel by pixel), and one GDI+ wrote.
/// GIF: a still, short sub-blocks, a frame with a transparent colour inside the screen, a local colour table, an
/// interlaced frame (Wuffs copies its first passes' rows down), an animation cut in either frame, and one GDI+ wrote.
///
/// A few lengths open in C# on Windows only, through its GDI+ fallback after Skia's codec failed ("opened by GDI+":
/// an RLE file cut right at its data); like the damaged PNGs they fail here (#930), and this checks they do.
#[test]
fn cut_off_bmps_and_gifs_open_as_in_csharp() {
    let goldens = read_pixels("cut.bin");
    let dir = std::env::temp_dir().join(format!("photo-editor-cut-bmp-gif-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    let (mut checked, mut by_gdi) = (0, 0);
    let mut refused = std::collections::HashMap::new();
    for line in read_text("cut.txt").lines().filter_map(|l| l.strip_prefix("cut ")) {
        let (head, outcome) = line.split_once(": ").expect("a cut line");
        let (file, range) = head.split_once(' ').expect("a file and its lengths");
        let (from, to) = range.split_once('-').expect("a range");
        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
        if !outcome.starts_with("opened") {
            refused.entry(file.to_string()).or_insert_with(|| outcome.to_string());
        }
        let bytes = std::fs::read(cut_dir().join(file)).unwrap();
        let golden = goldens.iter().find(|(n, _)| *n == format!("cut/{file}/{from}")).map(|(_, g)| g);
        let path = dir.join(file);
        for n in from..=to {
            std::fs::write(&path, &bytes[..n]).unwrap();
            if outcome == "opened by GDI+" {
                // Skia refuses it, as C# does off Windows.
                let message = refused.get(file).expect("a refused length before");
                check_outcome(&path, message, None, &mut failures);
                by_gdi += 1;
            } else {
                check_outcome(&path, outcome, golden, &mut failures);
            }
            checked += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("{checked} cut-off files, {by_gdi} only GDI+ opens");
    assert!(checked > 4000, "only {checked} cut-off files checked");
    assert!(failures.is_empty(), "{} of {checked}:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

fn heif_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/heif")
}

/// HEIF and AVIF files (#1022), with goldens written from C#. C# opens none of them, on any platform: Skia has no codec
/// for them and GDI+, its fallback, has none either (#1028). Here they open on Windows through WIC's HEIF decoder, to
/// exactly the pixels C#'s fallback would hand on if its decoder were WIC (the same decoder through WPF, saved as PNG
/// and opened with `SKBitmap.Decode`). Where a file doesn't decode (Linux, macOS, a Windows without the HEIF, HEVC or
/// AV1 extension, a cut-off file) it fails with C#'s message. The system reports a missing codec in ways that aren't
/// measured, so an intact file that doesn't decode counts as "no codec here"; but a codec decodes all of its files or
/// none of them. `SHAREX_REQUIRE_HEIF_CODECS=1` (Windows with the extensions) makes every intact file have to open.
#[test]
fn heif_and_avif_open_through_the_system_codecs() {
    let goldens = read_pixels("heif.bin");
    let text = read_text("heif.txt");
    let scratch = std::env::temp_dir().join(format!("photo-editor-heif-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    // Cut-off copies, made as for the goldens: half of the HEIC, the AVIF without its last 60 bytes.
    for (file, keep) in [("hevc.heic", (|n: usize| n / 2) as fn(usize) -> usize), ("av1.avif", |n| n - 60)] {
        let bytes = std::fs::read(heif_dir().join(file)).unwrap();
        std::fs::write(scratch.join(format!("cut_{file}")), &bytes[..keep(bytes.len())]).unwrap();
    }
    let mut failures = Vec::new();
    // Per coding (the file name's prefix): intact files that opened, and that didn't.
    let mut codings: std::collections::BTreeMap<&str, (Vec<&str>, Vec<&str>)> = Default::default();
    let mut cut = 0;
    for line in text.lines().filter_map(|l| l.strip_prefix("file ")) {
        let (file, outcome) = line.split_once(": ").expect("a file line");
        assert_ne!(outcome, "opened", "{file}: C# opens it now, so #1028 no longer holds");
        let path = if file.starts_with("cut_") { scratch.join(file) } else { heif_dir().join(file) };
        let wic = text.lines().find_map(|l| l.strip_prefix(&format!("wic {file}: "))).expect("a wic line");
        let decoded = image_io::decode_image(&path);
        let coding = file.split(['_', '.']).next().unwrap();
        if file.starts_with("cut_") {
            assert!(wic.starts_with("failed"), "{file}: WIC decoded the cut-off copy when the goldens were made");
            cut += 1;
        } else if decoded.is_some() {
            codings.entry(coding).or_default().0.push(file);
        } else {
            codings.entry(coding).or_default().1.push(file);
        }
        let Some(decoded) = decoded else {
            match image_io::open(&path) {
                Ok(_) => failures.push(format!("{file}: opens here but does not decode")),
                Err(e) if e.to_string() != outcome => failures.push(format!("{file}: {e}, C# says {outcome}")),
                Err(_) => {}
            }
            continue;
        };
        let golden = &goldens.iter().find(|(n, _)| *n == format!("wic/{file}")).unwrap_or_else(|| panic!("no golden for {file}")).1;
        if (decoded.width() as i32, decoded.height() as i32) != (golden.width, golden.height) {
            failures.push(format!("{file}: {}x{}, WIC through C# {}x{}", decoded.width(), decoded.height(), golden.width, golden.height));
            continue;
        }
        let d = diff(decoded.data(), &golden.rgba);
        if d.max > 0 {
            failures.push(format!("{file}: max {} in {} channels", d.max, d.channels));
        }
        // It opens as any opaque image does: one locked Background layer, titled by the file.
        match image_io::open(&path) {
            Ok(doc) if doc.title == file && doc.root().children().len() == 1 && doc.root().children()[0].is_background => {}
            Ok(doc) => failures.push(format!("{file}: opened as \"{}\" with {} layers", doc.title, doc.root().children().len())),
            Err(e) => failures.push(format!("{file}: {e}")),
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(cut, 2, "cut-off files");
    assert_eq!(codings.values().map(|(o, n)| o.len() + n.len()).sum::<usize>(), 6, "intact files");
    for (coding, (opened, not)) in &codings {
        println!("{coding}: {} opened, {} not decoded here (no codec; failed with C#'s message)", opened.len(), not.len());
        if !opened.is_empty() && !not.is_empty() {
            failures.push(format!("{coding}: {opened:?} decode but {not:?} don't"));
        }
    }
    // On a Windows that has the HEVC and AV1 extensions, set SHAREX_REQUIRE_HEIF_CODECS: every intact file must open, so
    // a regression that rejects them all can't pass as "no codec here".
    if cfg!(windows) && std::env::var_os("SHAREX_REQUIRE_HEIF_CODECS").is_some() {
        for coding in ["hevc", "av1"] {
            if codings.get(coding).is_none_or(|(opened, not)| opened.is_empty() || !not.is_empty()) {
                failures.push(format!("{coding}: SHAREX_REQUIRE_HEIF_CODECS is set, but its files don't all open"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A JPEG cut inside its SOS header fails on every platform, with C#'s message (#930). Skia's codec
/// refuses such a file; C# on Windows then opens some of these lengths through its GDI+ fallback (three lengths of each
/// JPEG measured), which this port does not copy. Here every length from just before the SOS marker to the byte before
/// the scan data starts must fail, so the lengths GDI+ opens are among them.
#[test]
fn a_jpeg_cut_inside_its_sos_header_does_not_open() {
    let bytes = std::fs::read(io_dir().join("cs_jpeg.jpg")).unwrap();
    // Walk the segments from SOI to the image's own SOS: a search for the bytes FF DA could match inside an earlier
    // segment, such as an EXIF thumbnail.
    let mut sos = 2;
    while bytes[sos + 1] != 0xDA {
        assert_eq!(bytes[sos], 0xFF, "a marker at {sos}");
        sos += 2 + usize::from(u16::from_be_bytes([bytes[sos + 2], bytes[sos + 3]]));
    }
    assert_eq!(bytes[sos], 0xFF, "the SOS marker at {sos}");
    let header = usize::from(u16::from_be_bytes([bytes[sos + 2], bytes[sos + 3]]));
    let data_start = sos + 2 + header;
    assert!(data_start < bytes.len(), "the scan data follows the header");
    let dir = std::env::temp_dir().join(format!("photo-editor-cut-jpeg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cut.jpg");
    let message = r#"Could not open "cut.jpg" because it is not a supported image or the file is damaged."#;
    let mut failures = Vec::new();
    for n in sos..data_start {
        std::fs::write(&path, &bytes[..n]).unwrap();
        match image_io::open(&path) {
            Ok(_) => failures.push(format!("{n} bytes: opens here")),
            Err(e) if e.to_string() != message => failures.push(format!("{n} bytes: {e}")),
            Err(_) => {}
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A damaged TIFF whose header claims 4 043 309 065 x 127 pixels (found by fuzzing) fails to open: the decoder's own
/// buffer is checked against the limit before it is allocated, where it asked for 2 TB and aborted the app.
#[test]
fn a_tiff_claiming_a_huge_size_fails_instead_of_aborting() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oversized/claims-4043309065x127.tif");
    assert!(sharex_photo_editor::image_io::decode_image(&path).is_none());
}
