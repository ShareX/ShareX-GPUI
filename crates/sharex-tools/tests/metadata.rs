//! The Metadata viewer's logic (`sharex_tools::metadata`), without a window: ShareX's own output for two images,
//! the copied text, grouping and search, and reading and stripping each container format.

mod common;

use common::{riff_chunk, temp_dir, tiff_with_make, value};
use sharex_tools::metadata::{self, MetadataError, MetadataValue};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/metadata").join(name)
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

fn read(path: &str) -> Vec<MetadataValue> {
    metadata::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn groups(entries: &[MetadataValue]) -> Vec<String> {
    metadata::group(entries).into_iter().map(|(name, _)| name).collect()
}

fn entry(group: &str, tag: &str, value: &str) -> MetadataValue {
    MetadataValue { group: group.into(), tag: tag.into(), value: value.into() }
}

/// ShareX's `MetadataService.ReadMetadataAsync` for the same two files, recorded from ShareX, without the File Name
/// (the files had another name there) and the File System times (they depend on the checkout). The items of XMP lists,
/// which ShareX leaves out but for their languages, are expected in their place.
#[test]
fn images_read_like_sharex() {
    let lists = [("Dublin Core title", "A title"), ("Dublin Core title (fr)", "Un titre"), ("Dublin Core subject", "one"), ("Dublin Core subject", "two & three")];
    for name in ["jpg", "png"] {
        let path = fixture(&format!("full.{name}")).to_string_lossy().into_owned();
        let theirs: serde_json::Value = serde_json::from_slice(&std::fs::read(fixture(&format!("sharex-full_{name}.json"))).unwrap()).unwrap();
        let mut theirs: Vec<serde_json::Value> =
            theirs["read"].as_array().unwrap().iter().filter(|x| x[1] != "File Name" && x[1] != "lang").cloned().collect();
        let rating = theirs.iter().position(|x| x[1] == "XMP Rating").unwrap();
        theirs.splice(rating..rating, lists.map(|(tag, value)| serde_json::json!(["XMP", tag, value])));

        let ours: Vec<serde_json::Value> = read(&path)
            .into_iter()
            .filter(|m| m.group != "File System" && m.tag != "File Name")
            .map(|m| serde_json::json!([m.group, m.tag, m.value]))
            .collect();
        assert_eq!(ours, theirs, "{name}");
    }
}

#[test]
fn every_file_gets_the_file_and_file_system_groups() {
    let path = fixture("full.png").to_string_lossy().into_owned();
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Name"), Some("full.png"));
    assert_eq!(value(&entries, "File", "File Type"), Some("PNG"));
    assert_eq!(value(&entries, "File", "File Type Extension"), Some("PNG"));
    assert_eq!(value(&entries, "File", "MIME Type"), Some("image/png"));
    let modified = value(&entries, "File System", "Modified").expect("a modified time");
    // `yyyy-MM-dd HH:mm:ss.fff K` in local time.
    assert_eq!(modified.len(), "2024-05-06 07:08:09.000 +00:00".len(), "{modified}");
}

#[test]
fn an_unknown_file_has_only_the_file_groups() {
    let dir = temp_dir("unknown");
    let path = write(&dir, "notes.txt", b"just some text");
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("Unknown"));
    assert_eq!(value(&entries, "File", "MIME Type"), Some("application/octet-stream"));
    assert_eq!(value(&entries, "File", "File Size"), Some("14 B"));
    assert!(entries.iter().all(|e| e.group == "File" || e.group == "File System"));
    assert!(!metadata::can_strip(&path));
}

#[test]
fn a_missing_file_is_reported_as_not_found() {
    let dir = temp_dir("missing");
    let path = dir.join("gone.jpg").to_string_lossy().into_owned();
    assert_eq!(metadata::read(&path), Err(MetadataError::FileNotFound));
    assert_eq!(metadata::strip(&path), Err(MetadataError::FileNotFound));
    assert!(!metadata::can_strip(&path));
    // A folder is not a file either.
    assert_eq!(metadata::read(&dir), Err(MetadataError::FileNotFound));
}

/// `BuildMetadataText`: a `# Group` line, the entries indented by four spaces as `Tag: Value`, a blank line between
/// groups, and no line break at the end.
#[test]
fn copied_text_lists_each_group_with_its_entries() {
    let entries = vec![entry("File", "File Name", "a.png"), entry("PNG", "Bit Depth", "8"), entry("file", "File Size", "1 B")];
    let nl = if cfg!(windows) { "\r\n" } else { "\n" };
    let expected = ["# File", "    File Name: a.png", "    File Size: 1 B", "", "# PNG", "    Bit Depth: 8"].join(nl);
    assert_eq!(metadata::build_text(&entries), expected);
    assert_eq!(metadata::build_text::<MetadataValue>(&[]), "");
}

/// `GroupBy(x => x.Group, StringComparer.OrdinalIgnoreCase)`: in order of first appearance, named by the first
/// spelling, entries in their order.
#[test]
fn groups_ignore_case_and_keep_the_first_spelling_and_order() {
    let entries = vec![entry("EXIF", "Make", "Canon"), entry("XMP", "Rating", "5"), entry("exif", "Model", "R5"), entry("Exif", "ISO", "100")];
    let grouped = metadata::group(&entries);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[0].0, "EXIF");
    assert_eq!(grouped[0].1.iter().map(|e| e.tag.as_str()).collect::<Vec<_>>(), ["Make", "Model", "ISO"]);
    assert_eq!(grouped[1].0, "XMP");
}

/// `ApplyFilter`: the trimmed search text found in the group, the tag or the value, ignoring case; an empty search
/// keeps everything.
#[test]
fn search_matches_group_tag_or_value_ignoring_case() {
    let entries = vec![entry("EXIF", "Make", "Canon"), entry("GPS", "GPS Latitude", "51 deg"), entry("PNG", "Color Type", "RGB")];
    let tags = |search: &str| metadata::filter(&entries, search).into_iter().map(|e| e.tag.clone()).collect::<Vec<_>>();
    assert_eq!(tags(""), ["Make", "GPS Latitude", "Color Type"]);
    assert_eq!(tags("   "), ["Make", "GPS Latitude", "Color Type"]);
    assert_eq!(tags("gps"), ["GPS Latitude"]);
    assert_eq!(tags(" canon "), ["Make"]);
    assert_eq!(tags("color"), ["Color Type"]);
    assert_eq!(tags("nothing"), Vec::<String>::new());
}

/// JPEG and PNG are rewritten without their metadata, as `RewriteJpeg` and `RewritePng` do: JPEG loses APP1 (EXIF,
/// XMP), APP13 (IPTC) and comments, PNG its eXIf, text and tIME chunks. The colour profile (APP2, iCCP), Adobe's
/// APP14 and a JPEG's orientation stay, and the image stays readable with the same pixels.
#[test]
fn stripping_a_jpeg_or_png_removes_its_metadata() {
    let dir = temp_dir("strip-images");
    for (name, gone, kept) in [
        ("jpg", &["GPS", "XMP", "IPTC", "Thumbnail"][..], &["JPEG", "ICC Profile", "Adobe"][..]),
        ("png", &["EXIF", "GPS", "XMP", "PNG Text", "Thumbnail"][..], &["PNG", "ICC Profile"][..]),
    ] {
        let path = dir.join(format!("full.{name}"));
        std::fs::copy(fixture(&format!("full.{name}")), &path).unwrap();
        let path = path.to_string_lossy().into_owned();
        let before = image::open(&path).unwrap().to_rgba8();
        assert!(metadata::can_strip(&path), "{name}");
        metadata::strip(&path).unwrap();
        let after = read(&path);
        let after_groups = groups(&after);
        for g in gone {
            assert!(!after_groups.iter().any(|a| a == g), "{name}: {g} is still there: {after_groups:?}");
        }
        for g in kept {
            assert!(after_groups.iter().any(|a| a == g), "{name}: {g} is gone: {after_groups:?}");
        }
        let exif: Vec<_> = after.iter().filter(|e| e.group == "EXIF").map(|e| e.tag.as_str()).collect();
        assert!(exif.iter().all(|tag| ["Byte Order", "Orientation"].contains(tag)), "{name}: {exif:?}");
        let pixels = image::open(&path).unwrap().to_rgba8();
        assert_eq!(before.dimensions(), pixels.dimensions(), "{name}");
        if name == "png" {
            assert_eq!(before.as_raw(), pixels.as_raw(), "PNG pixels are untouched");
        }
        // A second strip finds nothing to remove and leaves the file as it is.
        let bytes = std::fs::read(&path).unwrap();
        metadata::strip(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
    }
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

/// A phone's photo stays upright: of its EXIF only the orientation is kept, in either byte order, and one that needs no
/// turn keeps none.
#[test]
fn stripping_a_jpeg_keeps_how_it_is_turned() {
    let dir = temp_dir("strip-orientation");
    let mut plain = Vec::new();
    image::RgbImage::new(4, 2).write_to(&mut std::io::Cursor::new(&mut plain), image::ImageFormat::Jpeg).unwrap();
    // Two entries: the maker's name (four bytes, in the entry itself) and the orientation.
    let exif = |orientation: u16, little: bool| {
        let n16 = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let n32 = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut d = b"Exif\0\0".to_vec();
        d.extend(if little { b"II*\0" } else { b"MM\0*" });
        d.extend(n32(8));
        d.extend(n16(2));
        d.extend([&n16(0x010F)[..], &n16(2), &n32(4), b"ABC\0"].concat());
        d.extend([&n16(0x0112)[..], &n16(3), &n32(1), &n16(orientation), &n16(0)].concat());
        d.extend(n32(0));
        d
    };
    for (orientation, little) in [(6, true), (6, false), (3, true), (1, true)] {
        let segment = exif(orientation, little);
        let marker = [&[0xFF, 0xE1][..], &(segment.len() as u16 + 2).to_be_bytes()].concat();
        let path = write(&dir, "a.jpg", &[&plain[..2], &marker, &segment, &plain[2..]].concat());
        assert_eq!(value(&read(&path), "EXIF", "Make"), Some("ABC"));
        let before = read(&path);
        metadata::strip(&path).unwrap();
        let after = read(&path);
        assert_eq!(value(&after, "EXIF", "Make"), None, "{orientation}");
        let turned = value(&before, "EXIF", "Orientation").filter(|_| orientation != 1);
        assert_eq!(value(&after, "EXIF", "Orientation"), turned, "{orientation}");
        let tags: Vec<_> = after.iter().filter(|e| e.group == "EXIF").map(|e| e.tag.as_str()).collect();
        assert_eq!(tags, if orientation == 1 { &[][..] } else { &["Byte Order", "Orientation"][..] });
        assert_eq!(image::open(&path).unwrap().to_rgb8().dimensions(), (4, 2));
        let bytes = std::fs::read(&path).unwrap();
        metadata::strip(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "a second strip changes nothing");
    }
}

/// A 1 x 1 GIF with two comments, the first one empty (`21 FE 00`), before the image.
fn gif_with_comments() -> Vec<u8> {
    let mut d = b"GIF89a".to_vec();
    // Logical screen 1 x 1 with a two-colour global table.
    d.extend([1, 0, 1, 0, 0x80, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF]);
    d.extend([0x21, 0xFE, 0x00]);
    d.extend([0x21, 0xFE, 5]);
    d.extend(b"hello");
    d.push(0);
    // The image: one pixel of colour 0 (LZW minimum code size 2: clear, 0, end).
    d.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
    d.push(0x3B);
    d
}

/// GIF comments go, including an empty one, and the image is kept.
#[test]
fn stripping_a_gif_removes_its_comments_even_an_empty_one() {
    let dir = temp_dir("gif");
    let path = write(&dir, "a.gif", &gif_with_comments());
    assert_eq!(value(&read(&path), "GIF", "Comment"), Some("hello"));
    assert!(metadata::can_strip(&path));
    metadata::strip(&path).unwrap();
    assert_eq!(value(&read(&path), "GIF", "Comment"), None);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(2).any(|w| w == [0x21, 0xFE]), "no comment extension is left");
    assert_eq!(image::open(&path).unwrap().to_rgba8().dimensions(), (1, 1));
}

#[test]
fn bmp_and_tiff_cannot_be_stripped() {
    let dir = temp_dir("no-strip");
    let mut bmp = Vec::new();
    image::RgbImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp).unwrap();
    let bmp = write(&dir, "a.bmp", &bmp);
    assert_eq!(value(&read(&bmp), "File", "File Type"), Some("BMP"));
    assert!(!metadata::can_strip(&bmp));
    assert!(matches!(metadata::strip(&bmp), Err(MetadataError::Other(_))));
    let tiff = write(&dir, "a.tif", &tiff_with_make("Canon"));
    assert_eq!(value(&read(&tiff), "File", "File Type"), Some("TIFF"));
    assert!(!metadata::can_strip(&tiff));
}

// ------------------------------------------------------------------ containers, built byte by byte

/// A RIFF file of `form` with `chunks`.
fn riff(form: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut body = form.to_vec();
    for c in chunks {
        body.extend(c);
    }
    riff_chunk(b"RIFF", &body)
}

fn webp_with_exif() -> Vec<u8> {
    // VP8X: EXIF flag, a 16 x 8 canvas (stored as width - 1 and height - 1, 24 bits each).
    let vp8x = [0x08, 0, 0, 0, 15, 0, 0, 7, 0, 0];
    // VP8L: signature, then 14 bits of width - 1 and 14 of height - 1.
    let (w, h) = (16u32 - 1, 8u32 - 1);
    let bits = w | (h << 14);
    let mut vp8l = vec![0x2F];
    vp8l.extend(bits.to_le_bytes());
    riff(b"WEBP", &[riff_chunk(b"VP8X", &vp8x), riff_chunk(b"VP8L", &vp8l), riff_chunk(b"EXIF", &tiff_with_make("Canon"))])
}

fn avi_with_title(title: &str) -> Vec<u8> {
    let mut text = title.as_bytes().to_vec();
    text.push(0);
    let mut info = b"INFO".to_vec();
    info.extend(riff_chunk(b"INAM", &text));
    riff(b"AVI ", &[riff_chunk(b"LIST", &info)])
}

fn iso_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut d = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    d.extend(kind);
    d.extend(body);
    d
}

fn mp4_with_title(title: &str) -> Vec<u8> {
    let mut ftyp = b"isom".to_vec();
    ftyp.extend(512u32.to_be_bytes());
    ftyp.extend(b"isommp41");
    // QuickTime's `©nam`: a 16-bit length, a 16-bit language, then the text.
    let mut nam = (title.len() as u16).to_be_bytes().to_vec();
    nam.extend(0x55C4u16.to_be_bytes());
    nam.extend(title.as_bytes());
    let udta = iso_box(b"udta", &iso_box(b"\xA9nam", &nam));
    let mut d = iso_box(b"ftyp", &ftyp);
    d.extend(iso_box(b"moov", &udta));
    d.extend(iso_box(b"mdat", &[1, 2, 3, 4]));
    d
}

/// An EBML element with a one-byte size (payloads under 127 bytes).
fn ebml(id: &[u8], body: &[u8]) -> Vec<u8> {
    assert!(body.len() < 127);
    let mut d = id.to_vec();
    d.push(0x80 | body.len() as u8);
    d.extend(body);
    d
}

fn webm_with_title(title: &str) -> Vec<u8> {
    let mut d = ebml(&[0x1A, 0x45, 0xDF, 0xA3], &ebml(&[0x42, 0x82], b"webm"));
    let info = ebml(&[0x15, 0x49, 0xA9, 0x66], &[ebml(&[0x7B, 0xA9], title.as_bytes()), ebml(&[0x4D, 0x80], b"ShareX")].concat());
    d.extend(ebml(&[0x18, 0x53, 0x80, 0x67], &info));
    d
}

/// ASF's header object holding one Content Description object with only a title.
fn wmv_with_title(title: &str) -> Vec<u8> {
    const HEADER: [u8; 16] = [0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C];
    // 75B22633-668E-11CF-A6D9-00AA0062CE6C as a .NET Guid's bytes.
    const CONTENT_DESCRIPTION: [u8; 16] = [0x33, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C];
    let mut text: Vec<u8> = title.encode_utf16().flat_map(u16::to_le_bytes).collect();
    text.extend([0, 0]);
    let mut body = Vec::new();
    for len in [text.len() as u16, 0, 0, 0, 0] {
        body.extend(len.to_le_bytes());
    }
    body.extend(text);
    let mut object = CONTENT_DESCRIPTION.to_vec();
    object.extend(((body.len() + 24) as u64).to_le_bytes());
    object.extend(body);
    let mut d = HEADER.to_vec();
    d.extend(((object.len() + 30) as u64).to_le_bytes());
    d.extend(1u32.to_le_bytes());
    d.extend([1, 2]);
    d.extend(object);
    d
}

#[test]
fn webp_exif_is_read_and_stripped_in_place() {
    let dir = temp_dir("webp");
    let path = write(&dir, "a.webp", &webp_with_exif());
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("WebP"));
    assert_eq!(value(&entries, "WebP", "Image Size"), Some("16 x 8"));
    assert_eq!(value(&entries, "EXIF", "Make"), Some("Canon"));
    assert!(metadata::can_strip(&path));
    let len = std::fs::metadata(&path).unwrap().len();
    metadata::strip(&path).unwrap();
    let after = read(&path);
    assert_eq!(value(&after, "EXIF", "Make"), None);
    assert_eq!(value(&after, "WebP", "Image Size"), Some("16 x 8"));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len, "the EXIF chunk becomes padding of the same size");
}

/// The in-place strippers open the file as `FileShare.None` does: while another handle holds it locked, the strip
/// fails and the file is left as it was; once it is let go, the strip works.
#[test]
fn a_file_held_elsewhere_is_not_stripped_in_place() {
    let dir = temp_dir("held");
    let path = write(&dir, "a.webp", &webp_with_exif());
    let before = std::fs::read(&path).unwrap();
    let held = std::fs::File::options().read(true).write(true).open(&path).unwrap();
    held.lock().unwrap();
    assert!(matches!(metadata::strip(&path), Err(MetadataError::Other(_))));
    drop(held);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    metadata::strip(&path).unwrap();
    assert_eq!(value(&read(&path), "EXIF", "Make"), None);
}

#[test]
fn avi_info_is_read_and_stripped_in_place() {
    let dir = temp_dir("avi");
    let path = write(&dir, "a.avi", &avi_with_title("Holiday"));
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("AVI"));
    assert_eq!(value(&entries, "File", "MIME Type"), Some("video/x-msvideo"));
    assert_eq!(value(&entries, "AVI Info", "Title"), Some("Holiday"), "{entries:?}");
    assert!(metadata::can_strip(&path));
    let len = std::fs::metadata(&path).unwrap().len();
    metadata::strip(&path).unwrap();
    assert_eq!(value(&read(&path), "AVI Info", "Title"), None);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
}

/// A SubIFD pointer may have the type IFD (13), 32 bits like a LONG.
#[test]
fn a_sub_ifd_pointer_of_the_ifd_type_is_followed() {
    let dir = temp_dir("sub-ifd");
    let make = tiff_with_make("Canon");
    // The SubIFD is at 70000, past what 16 bits hold.
    let mut d = b"II*\0".to_vec();
    d.extend(8u32.to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(0x014Au16.to_le_bytes());
    d.extend(13u16.to_le_bytes());
    d.extend(1u32.to_le_bytes());
    d.extend(70000u32.to_le_bytes());
    d.resize(70000, 0);
    d.extend(&make[8..18]);
    d.extend((70000u32 + 18).to_le_bytes());
    d.extend(&make[22..]);
    let entries = read(&write(&dir, "a.tif", &d));
    assert_eq!(value(&entries, "SubIFD 1", "Make"), Some("Canon"), "{entries:?}");
}

#[test]
fn a_long_avis_duration_does_not_wrap() {
    let dir = temp_dir("avi-duration");
    let mut avih = vec![0u8; 56];
    avih[..4].copy_from_slice(&40_000u32.to_le_bytes());
    // Two hours at 25 frames a second: more microseconds than 32 bits hold.
    avih[16..20].copy_from_slice(&180_000u32.to_le_bytes());
    let hdrl = [b"hdrl".to_vec(), riff_chunk(b"avih", &avih)].concat();
    let entries = read(&write(&dir, "a.avi", &riff(b"AVI ", &[riff_chunk(b"LIST", &hdrl)])));
    assert_eq!(value(&entries, "AVI", "Duration"), Some("2:00:00.000"));
}

#[test]
fn mp4_user_data_is_read_and_stripped_in_place() {
    let dir = temp_dir("mp4");
    let path = write(&dir, "a.mp4", &mp4_with_title("Holiday"));
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("ISO Base Media"));
    assert_eq!(value(&entries, "File", "MIME Type"), Some("video/mp4"));
    assert_eq!(value(&entries, "ISO Base Media", "Major Brand"), Some("isom"));
    assert_eq!(value(&entries, "ISO Base Media", "Compatible Brands"), Some("isom, mp41"));
    assert_eq!(value(&entries, "QuickTime Metadata", "Title"), Some("Holiday"));
    assert!(metadata::can_strip(&path));
    let len = std::fs::metadata(&path).unwrap().len();
    metadata::strip(&path).unwrap();
    let after = read(&path);
    assert_eq!(value(&after, "QuickTime Metadata", "Title"), None);
    assert_eq!(value(&after, "ISO Base Media", "Major Brand"), Some("isom"));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
}

/// The XMP Adobe's programs write in a box of its own beside the film goes too; another program's `uuid` box stays.
#[test]
fn an_mp4s_xmp_box_is_stripped() {
    let dir = temp_dir("mp4-xmp");
    let xmp = [&0xBE7A_CFCB_97A9_42E8_9C71_9994_91E3_AFAC_u128.to_be_bytes()[..], b"<x:xmpmeta>someone</x:xmpmeta>"].concat();
    let other = [&[7; 16][..], b"kept"].concat();
    let original = [mp4_with_title("Holiday"), iso_box(b"uuid", &xmp), iso_box(b"uuid", &other)].concat();
    let path = write(&dir, "a.mp4", &original);
    metadata::strip(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), original.len());
    assert!(!bytes.windows(7).any(|w| w == b"someone"));
    assert!(bytes.ends_with(&iso_box(b"uuid", &other)));
}

/// The sample rate is an unsigned 16.16 number; read signed, 44.1 kHz was -21436 Hz.
#[test]
fn mp4_audio_shows_its_sample_rate() {
    let dir = temp_dir("mp4-audio");
    for (rate, expected) in [(22050u32, "22050 Hz"), (44100, "44100 Hz"), (48000, "48000 Hz")] {
        let hdlr = [&[0; 8][..], b"soun", &[0; 12]].concat();
        let mut sample = vec![0; 16];
        sample.extend([0, 2, 0, 16, 0, 0, 0, 0]);
        sample.extend((rate << 16).to_be_bytes());
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(iso_box(b"mp4a", &sample));
        let stbl = iso_box(b"stbl", &iso_box(b"stsd", &stsd));
        let mdia = [iso_box(b"hdlr", &hdlr), iso_box(b"minf", &stbl)].concat();
        let moov = iso_box(b"moov", &iso_box(b"trak", &iso_box(b"mdia", &mdia)));
        let file = [iso_box(b"ftyp", b"isom\0\0\x02\0isom"), moov].concat();
        let entries = read(&write(&dir, "a.mp4", &file));
        assert_eq!(value(&entries, "Track 1", "Channels"), Some("2"));
        assert_eq!(value(&entries, "Track 1", "Sample Rate"), Some(expected));
    }
}

/// HEIF and AVIF are ISO base media too, but only the video extensions can be stripped (`IsIsoVideoPath`).
#[test]
fn iso_still_images_are_read_but_not_stripped() {
    let dir = temp_dir("heic");
    let path = write(&dir, "a.heic", &mp4_with_title("Photo"));
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("HEIF"));
    assert_eq!(value(&entries, "File", "MIME Type"), Some("image/heif"));
    assert!(!metadata::can_strip(&path));
}

#[test]
fn a_heif_images_size_is_read() {
    let dir = temp_dir("heif-size");
    let mut ispe = vec![0; 4];
    ispe.extend(4032u32.to_be_bytes());
    ispe.extend(3024u32.to_be_bytes());
    let mut meta = vec![0; 4];
    meta.extend(iso_box(b"hdlr", &[0; 24]));
    meta.extend(iso_box(b"iprp", &iso_box(b"ipco", &iso_box(b"ispe", &ispe))));
    let mut d = iso_box(b"ftyp", b"heic\0\0\0\0heicmif1");
    d.extend(iso_box(b"meta", &meta));
    let entries = read(&write(&dir, "a.heic", &d));
    assert_eq!(value(&entries, "Image Properties", "Image Size"), Some("4032 x 3024"));
}

/// What a camera's `.mov` holds: `moov/meta` with a `keys` list and the `ilst` its values are numbered in.
#[test]
fn quicktime_keys_are_read_with_and_without_a_version() {
    let dir = temp_dir("mov-keys");
    let mut keys = vec![0, 0, 0, 0, 0, 0, 0, 1];
    keys.extend(iso_box(b"mdta", b"com.apple.quicktime.make"));
    let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
    data.extend(b"Camera");
    let item = iso_box(&1u32.to_be_bytes(), &iso_box(b"data", &data));
    let boxes = [iso_box(b"hdlr", &[0; 24]), iso_box(b"keys", &keys), iso_box(b"ilst", &item)].concat();
    for version in [&[][..], &[0; 4]] {
        let meta = [version, &boxes[..]].concat();
        let mut d = iso_box(b"ftyp", b"qt  \0\0\0\0qt  ");
        d.extend(iso_box(b"moov", &iso_box(b"meta", &meta)));
        let entries = read(&write(&dir, "a.mov", &d));
        assert_eq!(value(&entries, "Metadata", "com.apple.quicktime.make"), Some("Camera"));
    }
}

#[test]
fn matroska_info_is_read_and_stripped_in_place() {
    let dir = temp_dir("webm");
    let path = write(&dir, "a.webm", &webm_with_title("Holiday"));
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("Matroska / WebM"));
    assert_eq!(value(&entries, "EBML", "Document Type"), Some("webm"));
    assert_eq!(value(&entries, "Matroska Info", "Title"), Some("Holiday"));
    assert_eq!(value(&entries, "Matroska Info", "Muxing Application"), Some("ShareX"));
    assert!(metadata::can_strip(&path));
    let len = std::fs::metadata(&path).unwrap().len();
    metadata::strip(&path).unwrap();
    let after = read(&path);
    assert_eq!(value(&after, "Matroska Info", "Title"), None);
    assert_eq!(value(&after, "EBML", "Document Type"), Some("webm"));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
}

#[test]
fn asf_content_description_is_read_and_stripped_in_place() {
    let dir = temp_dir("wmv");
    let path = write(&dir, "a.wmv", &wmv_with_title("Holiday"));
    let entries = read(&path);
    assert_eq!(value(&entries, "File", "File Type"), Some("ASF / Windows Media"));
    assert_eq!(value(&entries, "ASF", "Header Object Count"), Some("1"));
    assert_eq!(value(&entries, "ASF Metadata", "Title"), Some("Holiday"));
    assert!(metadata::can_strip(&path));
    let len = std::fs::metadata(&path).unwrap().len();
    metadata::strip(&path).unwrap();
    assert_eq!(value(&read(&path), "ASF Metadata", "Title"), None);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), len);
}

/// Cut-off and corrupt files read what they can and never panic.
/// Boxes made to nest 200,000 deep would overflow the stack, which ends the whole app, if each was followed.
#[test]
fn boxes_nested_without_end_are_left_alone() {
    const LEVELS: usize = 200_000;
    let nested = |header: usize, one: &dyn Fn(usize) -> Vec<u8>| -> Vec<u8> { (1..=LEVELS).rev().flat_map(|level| one((level - 1) * header)).collect() };
    let dir = temp_dir("nested");

    let lists = nested(12, &|inside| [b"LIST".as_slice(), &(inside as u32 + 4).to_le_bytes(), b"hdrl"].concat());
    let avi = write(&dir, "nested.avi", &riff(b"AVI ", &[lists]));
    read(&avi);
    assert!(metadata::strip(&avi).is_err());

    let boxes = nested(8, &|inside| [(inside as u32 + 8).to_be_bytes().as_slice(), b"moov"].concat());
    let mp4 = write(&dir, "nested.mp4", &[iso_box(b"ftyp", b"isom\0\0\0\0"), boxes].concat());
    read(&mp4);
    assert!(metadata::strip(&mp4).is_err());

    // SimpleTag elements, each with a size of four bytes.
    let tags = nested(6, &|inside| [[0x67, 0xC8].as_slice(), &(0x1000_0000 | inside as u32).to_be_bytes()].concat());
    let size = |body: &[u8]| (0x1000_0000 | body.len() as u32).to_be_bytes().to_vec();
    let element = |id: &[u8], body: &[u8]| [id, &size(body), body].concat();
    let segment = element(&[0x18, 0x53, 0x80, 0x67], &element(&[0x12, 0x54, 0xC3, 0x67], &element(&[0x73, 0x73], &tags)));
    read(&write(&dir, "nested.mkv", &[ebml(&[0x1A, 0x45, 0xDF, 0xA3], &ebml(&[0x42, 0x82], b"webm")), segment].concat()));
}

#[test]
fn truncated_files_do_not_panic() {
    let dir = temp_dir("truncated");
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.jpg", std::fs::read(fixture("full.jpg")).unwrap()),
        ("a.png", std::fs::read(fixture("full.png")).unwrap()),
        ("a.webp", webp_with_exif()),
        ("a.avi", avi_with_title("Holiday")),
        ("a.mp4", mp4_with_title("Holiday")),
        ("a.webm", webm_with_title("Holiday")),
        ("a.wmv", wmv_with_title("Holiday")),
        ("a.tif", tiff_with_make("Canon")),
    ];
    for (name, bytes) in files {
        for cut in (1..bytes.len()).step_by((bytes.len() / 64).max(1)) {
            let path = write(&dir, name, &bytes[..cut]);
            let _ = metadata::read(&path);
        }
    }
}
