use super::*;
use crate::image_converter::gif::compress;
use crate::test_support::temp_folder;
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, Rgba};
use std::cell::Cell;
use std::io::Cursor;

const BLACK: u8 = 0;
const RED: u8 = 1;
const GREEN: u8 = 2;
const BLUE: u8 = 3;
const PALETTE: [[u8; 3]; 4] = [[0, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255]];

fn rgba(index: u8) -> Rgba<u8> {
    let [r, g, b] = PALETTE[index as usize];
    Rgba([r, g, b, 255])
}

const CLEAR: Rgba<u8> = Rgba([0, 0, 0, 0]);

/// One frame of a test GIF, drawn with the four-colour global palette.
#[derive(Clone)]
struct TestFrame {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    pixels: Vec<u8>,
    transparent: Option<u8>,
    disposal: u8,
    /// `None` writes no graphic control extension.
    delay: Option<u16>,
}

impl TestFrame {
    fn solid(width: u16, height: u16, color: u8, delay: u16) -> Self {
        Self {
            left: 0,
            top: 0,
            width,
            height,
            pixels: vec![color; usize::from(width) * usize::from(height)],
            transparent: None,
            disposal: 1,
            delay: Some(delay),
        }
    }

    fn patch(left: u16, top: u16, width: u16, height: u16, color: u8, delay: u16) -> Self {
        Self {
            left,
            top,
            ..Self::solid(width, height, color, delay)
        }
    }

    fn disposal(mut self, disposal: u8) -> Self {
        self.disposal = disposal;
        self
    }

    fn transparent(mut self, index: u8) -> Self {
        self.transparent = Some(index);
        self
    }
}

#[derive(Default)]
struct TestGif {
    width: u16,
    height: u16,
    frames: Vec<TestFrame>,
    repeat: Option<u16>,
    comment: bool,
    plain_text: bool,
}

impl TestGif {
    fn new(width: u16, height: u16, frames: Vec<TestFrame>) -> Self {
        Self {
            width,
            height,
            frames,
            ..Self::default()
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&[0x80 | 0x10 | 1, 0, 0]); // Global palette of 4 colours.
        for color in PALETTE {
            out.extend_from_slice(&color);
        }
        if let Some(repeat) = self.repeat {
            out.extend_from_slice(&netscape_loop_extension(repeat));
        }
        if self.comment {
            out.extend_from_slice(&[0x21, 0xFE, 5]);
            out.extend_from_slice(b"hello");
            out.push(0);
        }
        if self.plain_text {
            out.extend_from_slice(&[0x21, 0x01, 12, 0, 0, 0, 0, 8, 0, 8, 0, 8, 8, 1, 0]);
            out.extend_from_slice(&[1, b'a', 0]);
        }
        for frame in &self.frames {
            if let Some(delay) = frame.delay {
                out.extend_from_slice(&[0x21, 0xF9, 4]);
                out.push((frame.disposal << 2) | u8::from(frame.transparent.is_some()));
                out.extend_from_slice(&delay.to_le_bytes());
                out.extend_from_slice(&[frame.transparent.unwrap_or(0), 0]);
            }
            out.push(0x2C);
            for value in [frame.left, frame.top, frame.width, frame.height] {
                out.extend_from_slice(&value.to_le_bytes());
            }
            out.push(0);
            out.push(2);
            for chunk in compress(&frame.pixels, 2).chunks(255) {
                out.push(chunk.len() as u8);
                out.extend_from_slice(chunk);
            }
            out.push(0);
        }
        out.push(0x3B);
        out
    }

    fn document(&self) -> GifTrimmerDocument {
        GifTrimmerDocument::from_bytes(PathBuf::from("test.gif"), self.bytes())
            .expect("a valid test GIF")
    }
}

fn never() -> bool {
    false
}

fn render(document: &GifTrimmerDocument, index: usize) -> RgbaImage {
    document
        .render_frame(index, u32::MAX, &never)
        .expect("render")
        .expect("not cancelled")
}

/// A document opened from a real file in `folder`, so exports have a source path.
fn document_in(folder: &Path, gif: &TestGif) -> GifTrimmerDocument {
    let path = folder.join("source.gif");
    fs::write(&path, gif.bytes()).unwrap();
    GifTrimmerDocument::open(&path).expect("open")
}

fn export(
    document: &GifTrimmerDocument,
    output: &Path,
    request: GifExportRequest,
) -> Result<GifExportOutcome> {
    document.export(output, &request, &mut |_| {}, &never)
}

fn full_request(
    document: &GifTrimmerDocument,
    first_frame: usize,
    end_frame: usize,
) -> GifExportRequest {
    GifExportRequest {
        first_frame,
        end_frame,
        reencode: false,
        crop: document.bounds(),
        width: document.width(),
        height: document.height(),
    }
}

fn error_of(result: Result<impl fmt::Debug>) -> GifTrimmerError {
    *result
        .expect_err("an error")
        .downcast_ref::<GifTrimmerError>()
        .expect("a trimmer error")
}

/// Four full frames of 10, 20, 30 and 40 centiseconds.
fn four_colours() -> TestGif {
    TestGif::new(
        4,
        3,
        vec![
            TestFrame::solid(4, 3, BLACK, 10),
            TestFrame::solid(4, 3, RED, 20),
            TestFrame::solid(4, 3, GREEN, 30),
            TestFrame::solid(4, 3, BLUE, 40),
        ],
    )
}

fn leftover_temporary_files(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".sharex-gif-"))
        .collect()
}

// --- Parsing ------------------------------------------------------------------------------------------------

#[test]
fn open_reads_size_frames_timeline_and_loop() {
    let mut gif = four_colours();
    gif.repeat = Some(3);
    let document = gif.document();
    assert_eq!((document.width(), document.height()), (4, 3));
    assert_eq!(document.frame_count(), 4);
    assert_eq!(document.duration_centiseconds(), 100);
    assert_eq!(document.duration(), 1.0);
    assert_eq!(document.frame_start_centiseconds(2), 30);
    assert_eq!(document.frame_start(4), 1.0);
    assert_eq!(document.frame_end(1), 0.3);
    assert_eq!(document.frame_delay_centiseconds(3), 40);
    assert_eq!(document.repeat_count(), Some(3));
    assert_eq!(four_colours().document().repeat_count(), None);
}

#[test]
fn a_zero_delay_counts_as_one_and_a_missing_control_block_as_ten() {
    let mut frames = four_colours().frames;
    frames[0].delay = Some(0);
    frames[1].delay = None;
    let document = TestGif::new(4, 3, frames).document();
    assert_eq!(document.frame_delay_centiseconds(0), 1);
    assert_eq!(document.frame_delay_centiseconds(1), 10);
    assert_eq!(document.duration_centiseconds(), 1 + 10 + 30 + 40);
}

#[test]
fn open_refuses_what_is_not_an_animated_gif() {
    use GifTrimmerError::*;
    let parse = |bytes: &[u8]| {
        GifTrimmerDocument::from_bytes(PathBuf::from("x.gif"), bytes.to_vec()).map(|_| ())
    };
    let good = four_colours().bytes();

    assert_eq!(error_of(parse(b"PNG\x0d\x0a")), InvalidGif);
    assert_eq!(
        error_of(parse(&good[..good.len() - 1])),
        InvalidGif,
        "no trailer"
    );
    assert_eq!(error_of(parse(&good[..40])), InvalidGif, "cut short");

    let one_frame = TestGif::new(4, 3, vec![TestFrame::solid(4, 3, RED, 10)]);
    assert_eq!(error_of(parse(&one_frame.bytes())), InvalidGif);

    let mut plain_text = four_colours();
    plain_text.plain_text = true;
    assert_eq!(error_of(parse(&plain_text.bytes())), UnsupportedGif);

    let mut outside = four_colours();
    outside.frames[1] = TestFrame::patch(2, 0, 3, 3, RED, 10);
    assert_eq!(error_of(parse(&outside.bytes())), InvalidGif);

    let mut zero_screen = good.clone();
    zero_screen[6..8].copy_from_slice(&[0, 0]);
    assert_eq!(error_of(parse(&zero_screen)), InvalidGif);

    // Two graphic control extensions before one image.
    let mut double_control = good[..25].to_vec();
    double_control.extend_from_slice(&[0x21, 0xF9, 4, 4, 10, 0, 0, 0]);
    double_control.extend_from_slice(&good[25..]);
    assert_eq!(error_of(parse(&double_control)), InvalidGif);
}

#[test]
fn open_needs_an_existing_file_ending_in_gif() {
    let folder = temp_folder("gif-trimmer", "open");
    let bytes = four_colours().bytes();
    let wrong = folder.join("animation.png");
    fs::write(&wrong, &bytes).unwrap();
    assert_eq!(
        error_of(GifTrimmerDocument::open(&wrong)),
        GifTrimmerError::InvalidGif
    );
    assert_eq!(
        error_of(GifTrimmerDocument::open(&folder.join("missing.gif"))),
        GifTrimmerError::InvalidGif
    );
    let upper = folder.join("ANIMATION.GIF");
    fs::write(&upper, &bytes).unwrap();
    let document = GifTrimmerDocument::open(&upper).expect("upper-case extension");
    assert!(document.file_path().is_absolute());
    assert_eq!(document.file_path(), upper);
}

#[test]
fn the_error_messages_are_legacys() {
    assert_eq!(
        GifTrimmerError::UseReencode.to_string(),
        "This cut needs earlier frames and cannot be saved losslessly. Select Re-encode trim mode and save again."
    );
    assert_eq!(
        GifTrimmerError::InvalidGif.to_string(),
        "Select an animated GIF with at least two frames."
    );
}

// --- Timeline -----------------------------------------------------------------------------------------------

#[test]
fn frame_at_finds_the_frame_showing() {
    let document = four_colours().document(); // Starts 0, 10, 30, 60; ends at 100.
    assert_eq!(document.frame_at(-1.0), 0);
    assert_eq!(document.frame_at(0.0), 0);
    assert_eq!(document.frame_at(0.099), 0);
    assert_eq!(document.frame_at(0.1), 1);
    assert_eq!(document.frame_at(0.29), 1);
    assert_eq!(document.frame_at(0.3), 2);
    assert_eq!(document.frame_at(0.6), 3);
    assert_eq!(document.frame_at(1.0), 3);
    assert_eq!(document.frame_at(99.0), 3);
    assert_eq!(document.frame_at(f64::NAN), 0);
    assert_eq!(document.frame_at(f64::INFINITY), 3);
}

#[test]
fn frame_at_lands_on_a_boundary_given_in_seconds() {
    // 29 / 100 * 100 is 28.999999999999996 in binary floating point; the boundary still counts.
    let mut frames = vec![TestFrame::solid(1, 1, RED, 29)];
    frames.push(TestFrame::solid(1, 1, BLUE, 10));
    let document = TestGif::new(1, 1, frames).document();
    assert_eq!(document.frame_at(document.frame_start(1)), 1);
}

#[test]
fn nearest_boundary_rounds_to_the_closest_and_ties_go_later() {
    let document = four_colours().document(); // Boundaries 0, 10, 30, 60, 100.
    assert_eq!(document.nearest_boundary(0.0, false), 0);
    assert_eq!(document.nearest_boundary(0.04, false), 0);
    assert_eq!(
        document.nearest_boundary(0.05, false),
        1,
        "a tie goes later"
    );
    assert_eq!(document.nearest_boundary(0.19, false), 1);
    assert_eq!(document.nearest_boundary(0.2, false), 2);
    assert_eq!(
        document.nearest_boundary(0.9, false),
        3,
        "the end is not a start"
    );
    assert_eq!(document.nearest_boundary(0.9, true), 4);
    assert_eq!(document.nearest_boundary(5.0, true), 4);
    assert_eq!(document.nearest_boundary(-5.0, true), 0);

    // Half a centisecond rounds to even, as `Math.Round` does: 10.5 to 10, 11.5 to 12. Boundaries one
    // centisecond apart make each choice land on a different frame.
    let close = TestGif::new(
        1,
        1,
        vec![
            TestFrame::solid(1, 1, RED, 10),
            TestFrame::solid(1, 1, GREEN, 1),
            TestFrame::solid(1, 1, BLUE, 1),
            TestFrame::solid(1, 1, BLACK, 10),
        ],
    )
    .document(); // Boundaries 0, 10, 11, 12, 22.
    assert_eq!(close.nearest_boundary(0.105, false), 1, "10.5 rounds to 10");
    assert_eq!(close.nearest_boundary(0.115, false), 3, "11.5 rounds to 12");
}

#[test]
fn thumbnails_are_at_each_twelfth_of_the_duration() {
    let document = four_colours().document(); // 100 cs: twelfths at 0, 8, 16, 25, 33, 41, 50, 58, 66, 75, 83, 91.
    assert_eq!(
        document.thumbnail_frames(),
        vec![0, 0, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]
    );
}

#[test]
fn default_output_name_adds_trimmed() {
    assert_eq!(
        default_output_file_name(Path::new("/tmp/cat.dance.gif")),
        "cat.dance-trimmed.gif"
    );
}

// --- Rendering ----------------------------------------------------------------------------------------------

/// Frames that exercise every disposal: a blue background, a transparent red patch kept, a green patch
/// cleared afterwards, a black patch restored afterwards, and a last red patch.
fn disposals() -> TestGif {
    let mut transparent_patch = TestFrame::patch(0, 0, 2, 2, RED, 10).transparent(BLACK);
    transparent_patch.pixels = vec![RED, BLACK, BLACK, RED];
    TestGif::new(
        4,
        4,
        vec![
            TestFrame::solid(4, 4, BLUE, 10),
            transparent_patch,
            TestFrame::patch(2, 0, 2, 2, GREEN, 10).disposal(2),
            TestFrame::patch(0, 2, 2, 2, BLACK, 10).disposal(3),
            TestFrame::patch(2, 2, 1, 1, RED, 10),
        ],
    )
}

fn expected_disposal_frames() -> Vec<Vec<Rgba<u8>>> {
    let (b, r, g, k, c) = (rgba(BLUE), rgba(RED), rgba(GREEN), rgba(BLACK), CLEAR);
    #[rustfmt::skip]
    let frames = vec![
        vec![b, b, b, b,  b, b, b, b,  b, b, b, b,  b, b, b, b],
        vec![r, b, b, b,  b, r, b, b,  b, b, b, b,  b, b, b, b],
        vec![r, b, g, g,  b, r, g, g,  b, b, b, b,  b, b, b, b],
        vec![r, b, c, c,  b, r, c, c,  k, k, b, b,  k, k, b, b],
        vec![r, b, c, c,  b, r, c, c,  b, b, r, b,  b, b, b, b],
    ];
    frames
}

#[test]
fn frames_compose_with_transparency_and_every_disposal() {
    let document = disposals().document();
    for (index, expected) in expected_disposal_frames().iter().enumerate() {
        let frame = render(&document, index);
        assert_eq!(
            frame.pixels().copied().collect::<Vec<_>>(),
            *expected,
            "frame {index}"
        );
    }
}

#[test]
fn rendering_in_any_order_gives_the_same_frames() {
    let document = disposals().document();
    let expected = expected_disposal_frames();
    for index in [4, 2, 3, 0, 4, 1, 3, 3, 0] {
        let frame = render(&document, index);
        assert_eq!(
            frame.pixels().copied().collect::<Vec<_>>(),
            expected[index],
            "frame {index}"
        );
    }
}

#[test]
fn composition_matches_the_image_crate_animation_decoder() {
    // An independent composer for the disposals both implement the same way (keep and clear).
    let mut gif = disposals();
    gif.frames.truncate(3);
    gif.frames
        .push(TestFrame::patch(1, 1, 3, 2, BLUE, 10).disposal(2));
    gif.frames
        .push(TestFrame::patch(0, 3, 4, 1, GREEN, 10).transparent(GREEN));
    gif.frames.push(TestFrame::patch(3, 3, 1, 1, RED, 10));
    let bytes = gif.bytes();
    let reference: Vec<RgbaImage> = GifDecoder::new(Cursor::new(bytes))
        .unwrap()
        .into_frames()
        .map(|frame| frame.unwrap().into_buffer())
        .collect();
    let document = gif.document();
    assert_eq!(reference.len(), document.frame_count());
    for (index, expected) in reference.iter().enumerate() {
        assert_eq!(render(&document, index), *expected, "frame {index}");
    }
}

#[test]
fn a_full_opaque_frame_starts_composition_afresh() {
    let gif = disposals();
    let document = gif.document();
    let structure = &document.gif;
    assert_eq!(structure.independent_start(0), 0);
    assert_eq!(structure.independent_start(2), 0);
    let mut cleared = gif.frames;
    cleared[2] = TestFrame::solid(4, 4, GREEN, 10).disposal(2);
    let cleared = TestGif::new(4, 4, cleared).document();
    assert_eq!(cleared.gif.independent_start(2), 2, "full and opaque");
    assert_eq!(cleared.gif.independent_start(3), 3, "after a full clear");
    assert_eq!(cleared.gif.independent_start(4), 3);
}

#[test]
fn render_scales_down_to_the_largest_dimension_but_never_up() {
    let document = TestGif::new(
        40,
        20,
        vec![
            TestFrame::solid(40, 20, RED, 10),
            TestFrame::solid(40, 20, BLUE, 10),
        ],
    )
    .document();
    let small = document.render_frame(1, 10, &never).unwrap().unwrap();
    assert_eq!(small.dimensions(), (10, 5));
    assert!(small.pixels().all(|pixel| *pixel == rgba(BLUE)));
    let full = document.render_frame(1, 1000, &never).unwrap().unwrap();
    assert_eq!(full.dimensions(), (40, 20));
    let tiny = document.render_frame(0, 1, &never).unwrap().unwrap();
    assert_eq!(tiny.dimensions(), (1, 1));
}

#[test]
fn render_can_be_cancelled_and_then_resumes() {
    let document = disposals().document();
    assert!(
        document
            .render_frame(4, u32::MAX, &|| true)
            .unwrap()
            .is_none()
    );
    let calls = Cell::new(0);
    let cancel_after_two = || {
        calls.set(calls.get() + 1);
        calls.get() > 2
    };
    assert!(
        document
            .render_frame(4, u32::MAX, &cancel_after_two)
            .unwrap()
            .is_none()
    );
    let frame = render(&document, 4);
    assert_eq!(
        frame.pixels().copied().collect::<Vec<_>>(),
        expected_disposal_frames()[4]
    );
    assert!(document.render_frame(5, u32::MAX, &never).is_err());
}

// --- Lossless export ----------------------------------------------------------------------------------------

#[test]
fn lossless_export_copies_the_selected_frames_byte_for_byte() {
    let folder = temp_folder("gif-trimmer", "lossless");
    let mut gif = four_colours();
    gif.repeat = Some(0);
    gif.comment = true;
    let document = document_in(&folder, &gif);
    let output = folder.join("out.gif");
    let mut reports = Vec::new();
    let outcome = document
        .export(
            &output,
            &full_request(&document, 1, 3),
            &mut |p| reports.push(p),
            &never,
        )
        .unwrap();
    assert_eq!(outcome, GifExportOutcome::Saved);
    assert_eq!(reports, vec![50.0, 100.0]);

    let expected = {
        let mut trimmed = four_colours();
        trimmed.repeat = Some(0);
        trimmed.comment = true;
        trimmed.frames = trimmed.frames[1..3].to_vec();
        trimmed.bytes()
    };
    assert_eq!(fs::read(&output).unwrap(), expected);
    assert!(leftover_temporary_files(&folder).is_empty());

    let trimmed = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!(trimmed.frame_count(), 2);
    assert_eq!(trimmed.duration_centiseconds(), 50);
    assert_eq!(trimmed.repeat_count(), Some(0));
}

#[test]
fn lossless_export_checks_a_partial_first_frame_against_the_original() {
    let folder = temp_folder("gif-trimmer", "validate");
    let document = document_in(&folder, &disposals());

    // Frame 2 is a green patch over what frames 0 and 1 drew: without them it shows something else.
    let output = folder.join("out.gif");
    assert_eq!(
        export(&document, &output, full_request(&document, 2, 5)).unwrap(),
        GifExportOutcome::NeedsReencode
    );
    assert!(!output.exists());
    assert!(leftover_temporary_files(&folder).is_empty());

    // A partial frame over a blank area of the original still matches.
    let gif = TestGif::new(
        4,
        4,
        vec![
            TestFrame::patch(0, 0, 2, 2, RED, 10).disposal(2),
            TestFrame::patch(2, 2, 2, 2, BLUE, 10),
            TestFrame::patch(0, 0, 1, 1, GREEN, 10),
        ],
    );
    let document = document_in(&folder, &gif);
    assert!(document.gif.needs_visual_validation(1));
    assert_eq!(
        export(&document, &output, full_request(&document, 1, 3)).unwrap(),
        GifExportOutcome::Saved
    );
}

#[test]
fn a_cut_starting_on_a_restore_previous_frame_needs_a_reencode() {
    let folder = temp_folder("gif-trimmer", "restore");
    let mut frames = four_colours().frames;
    frames[1] = frames[1].clone().disposal(3);
    let document = document_in(&folder, &TestGif::new(4, 3, frames));
    assert!(!document.can_copy_selection(1, 3));
    assert!(
        document.can_copy_selection(1, 2),
        "a single frame can be copied"
    );
    assert!(document.can_copy_selection(0, 3));
    let output = folder.join("out.gif");
    fs::write(&output, b"keep").unwrap();
    assert_eq!(
        export(&document, &output, full_request(&document, 1, 3)).unwrap(),
        GifExportOutcome::NeedsReencode
    );
    assert_eq!(
        fs::read(&output).unwrap(),
        b"keep",
        "the existing output is untouched"
    );

    let mut reencode = full_request(&document, 1, 3);
    reencode.reencode = true;
    assert_eq!(
        export(&document, &output, reencode).unwrap(),
        GifExportOutcome::Saved
    );
    let saved = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!(saved.frame_count(), 2);
}

#[test]
fn export_refuses_the_source_a_wrong_extension_and_bad_requests() {
    let folder = temp_folder("gif-trimmer", "refuse");
    let document = document_in(&folder, &four_colours());
    let request = full_request(&document, 1, 3);
    assert_eq!(
        error_of(export(&document, &folder.join("source.gif"), request)),
        GifTrimmerError::SourceOverwrite
    );
    assert_eq!(
        error_of(export(&document, &folder.join("SOURCE.GIF"), request)),
        GifTrimmerError::SourceOverwrite
    );
    assert_eq!(
        error_of(export(
            &document,
            &folder.join("sub").join("..").join("source.gif"),
            request
        )),
        GifTrimmerError::SourceOverwrite
    );
    assert_eq!(
        error_of(export(&document, &folder.join("out.png"), request)),
        GifTrimmerError::OutputExtension
    );
    let out = folder.join("out.gif");
    assert_eq!(
        error_of(export(&document, Path::new(""), request)),
        GifTrimmerError::OutputExtension
    );
    assert!(export(&document, &out, full_request(&document, 2, 2)).is_err());
    assert!(export(&document, &out, full_request(&document, 0, 5)).is_err());
    let mut outside = request;
    outside.crop = CropRect::new(1, 0, 4, 3);
    assert!(export(&document, &out, outside).is_err());
    let mut no_size = request;
    no_size.width = 0;
    assert!(export(&document, &out, no_size).is_err());
    assert!(!out.exists());
}

#[test]
fn a_cancelled_export_leaves_nothing_behind() {
    let folder = temp_folder("gif-trimmer", "cancel");
    let document = document_in(&folder, &four_colours());
    let output = folder.join("out.gif");
    for reencode in [false, true] {
        let mut request = full_request(&document, 0, 3);
        request.reencode = reencode;
        let calls = Cell::new(0);
        let cancel_later = || {
            calls.set(calls.get() + 1);
            calls.get() > 3
        };
        let outcome = document
            .export(&output, &request, &mut |_| {}, &cancel_later)
            .unwrap();
        assert_eq!(outcome, GifExportOutcome::Cancelled, "reencode {reencode}");
        assert!(!output.exists());
        assert!(leftover_temporary_files(&folder).is_empty());
    }
}

// --- Re-encode ----------------------------------------------------------------------------------------------

#[test]
fn reencode_keeps_frames_delays_and_loop() {
    let folder = temp_folder("gif-trimmer", "reencode");
    let mut gif = disposals();
    gif.repeat = Some(2);
    let document = document_in(&folder, &gif);
    let output = folder.join("out.gif");
    let mut request = full_request(&document, 1, 5);
    request.reencode = true;
    let mut reports = Vec::new();
    let outcome = document
        .export(&output, &request, &mut |p| reports.push(p), &never)
        .unwrap();
    assert_eq!(outcome, GifExportOutcome::Saved);
    assert_eq!(reports, vec![25.0, 50.0, 75.0, 100.0]);

    let saved = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!(saved.frame_count(), 4);
    assert_eq!(saved.repeat_count(), Some(2));
    assert_eq!(saved.duration_centiseconds(), 40);
    // Every saved frame is the whole composed frame, so each shows exactly what the original did.
    for index in 0..4 {
        assert_eq!(
            render(&saved, index),
            render(&document, index + 1),
            "frame {index}"
        );
    }
}

#[test]
fn reencode_without_a_loop_extension_writes_none() {
    let folder = temp_folder("gif-trimmer", "noloop");
    let document = document_in(&folder, &four_colours());
    let output = folder.join("out.gif");
    let mut request = full_request(&document, 0, 2);
    request.reencode = true;
    export(&document, &output, request).unwrap();
    assert_eq!(
        GifTrimmerDocument::open(&output).unwrap().repeat_count(),
        None
    );
}

#[test]
fn cropping_and_scaling_reencode_to_the_new_size() {
    let folder = temp_folder("gif-trimmer", "crop");
    let document = document_in(&folder, &disposals());
    let output = folder.join("out.gif");

    let mut cropped = full_request(&document, 3, 5);
    cropped.crop = CropRect::new(0, 2, 2, 2);
    cropped.width = 2;
    cropped.height = 2;
    assert_eq!(
        export(&document, &output, cropped).unwrap(),
        GifExportOutcome::Saved
    );
    let saved = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!((saved.width(), saved.height()), (2, 2));
    // The black patch, sampled with Mitchell like legacy: its edge takes a little of the blue around it.
    assert!(
        render(&saved, 0).pixels().all(|pixel| pixel.0[0] < 16
            && pixel.0[1] < 16
            && pixel.0[2] < 32
            && pixel.0[3] == 255),
        "{:?}",
        pixels(&render(&saved, 0))
    );
    // Blue, with a little of the red pixel just outside the crop.
    assert!(
        render(&saved, 1)
            .pixels()
            .all(|pixel| pixel.0[0] < 32 && pixel.0[1] == 0 && pixel.0[2] > 224),
        "{:?}",
        pixels(&render(&saved, 1))
    );

    let mut scaled = full_request(&document, 0, 2);
    scaled.width = 8;
    scaled.height = 8;
    assert_eq!(
        export(&document, &output, scaled).unwrap(),
        GifExportOutcome::Saved
    );
    let saved = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!((saved.width(), saved.height()), (8, 8));
    assert!(render(&saved, 0).pixels().all(|pixel| *pixel == rgba(BLUE)));
}

#[test]
fn reencode_keeps_transparent_pixels_transparent() {
    let folder = temp_folder("gif-trimmer", "transparent");
    let mut first = TestFrame::patch(1, 1, 2, 2, RED, 10);
    first.pixels = vec![RED, GREEN, GREEN, RED];
    let gif = TestGif::new(4, 4, vec![first, TestFrame::patch(0, 0, 1, 1, BLUE, 10)]);
    let document = document_in(&folder, &gif);
    let output = folder.join("out.gif");
    let mut request = full_request(&document, 0, 2);
    request.reencode = true;
    export(&document, &output, request).unwrap();
    let saved = GifTrimmerDocument::open(&output).unwrap();
    assert_eq!(render(&saved, 1), render(&document, 1));
    assert_eq!(*render(&saved, 1).get_pixel(3, 3), CLEAR);
}

// --- State --------------------------------------------------------------------------------------------------

#[test]
fn a_new_state_selects_everything_losslessly() {
    let document = four_colours().document();
    let state = GifTrimmerState::new(&document);
    assert_eq!((state.position(), state.start(), state.end()), (0, 0, 4));
    assert_eq!(state.crop(), document.bounds());
    assert_eq!(state.output_size(), (4, 3));
    assert!(!state.reencode());
    assert!(!state.is_transformed());
    assert!(!state.can_trim(), "nothing to trim yet");
    assert!(state.can_play());
    assert!(state.export_request(&document).is_none());
}

#[test]
fn start_and_end_snap_to_frames_and_keep_one_frame_selected() {
    let document = four_colours().document(); // Boundaries 0, 10, 30, 60, 100.
    let mut state = GifTrimmerState::new(&document);
    assert!(state.set_start(&document, 0.12));
    assert_eq!((state.start(), state.position()), (1, 1));
    assert!(state.set_end(&document, 0.5));
    assert_eq!((state.end(), state.position()), (3, 2));
    assert!(state.can_trim());

    // The end cannot move to or before the start, nor the start to or after the end.
    state.set_end(&document, 0.0);
    assert_eq!(state.end(), 2);
    state.set_start(&document, 9.0);
    assert_eq!(state.start(), 1);
    assert!(!state.can_play(), "one frame selected");

    assert!(!state.set_start(&document, 0.1), "unchanged");
    assert!(state.set_start_time(&document, "00:00:00.000"));
    assert_eq!(state.start(), 0);
    assert!(!state.set_end_time(&document, "nonsense"));
    assert!(state.set_end_time(&document, "0:0:1"));
    assert_eq!(state.end(), 4);
}

#[test]
fn here_buttons_reset_and_seeking() {
    let document = four_colours().document();
    let mut state = GifTrimmerState::new(&document);
    assert!(state.step(2));
    assert!(!state.set_start_here(), "the playhead is already there");
    assert_eq!(state.start(), 2);
    assert!(state.step(-5));
    assert_eq!(state.position(), 0);
    assert!(state.set_end_here());
    assert_eq!((state.start(), state.end(), state.position()), (2, 3, 2));
    assert!(state.step(10));
    assert_eq!(state.position(), 3);
    assert!(!state.set_start_here(), "the start stays before the end");
    assert_eq!((state.start(), state.end(), state.position()), (2, 3, 3));

    assert!(state.seek(&document, 0.35));
    assert_eq!(state.position(), 2);
    assert!(!state.seek_to_start());
    assert!(state.seek_to_end());
    assert_eq!(state.position(), 3);

    assert!(state.reset_selection());
    assert_eq!((state.start(), state.end(), state.position()), (0, 4, 0));
    assert!(!state.reset_selection());
}

#[test]
fn playback_runs_through_the_selection_and_stops_on_its_last_frame() {
    let document = four_colours().document();
    let mut state = GifTrimmerState::new(&document);
    state.set_start(&document, 0.1);
    state.set_end(&document, 0.6); // Frames 1 and 2.
    assert_eq!(state.position(), 2, "on the last selected frame");
    assert!(
        state.start_playback(),
        "from the start when on the last frame"
    );
    assert_eq!(state.position(), 1);
    assert_eq!(state.playback_delay_centiseconds(&document), 20);
    assert!(state.advance_playback());
    assert_eq!(state.position(), 2);
    assert!(!state.advance_playback(), "stops");
    assert_eq!(state.position(), 2);

    state.step(-1);
    assert!(!state.start_playback(), "inside the selection: stays");
}

#[test]
fn cropping_or_scaling_forces_reencode_until_reset() {
    let document = TestGif::new(
        100,
        50,
        vec![
            TestFrame::solid(100, 50, RED, 10),
            TestFrame::solid(100, 50, BLUE, 10),
        ],
    )
    .document();
    let mut state = GifTrimmerState::new(&document);
    state.set_crop(90, 40, 140, 90);
    assert_eq!(
        state.crop(),
        CropRect::new(90, 40, 10, 10),
        "clipped to the GIF"
    );
    assert!(state.is_transformed() && state.reencode() && state.can_trim());
    assert!(!state.can_use_lossless());
    state.set_lossless();
    assert!(state.reencode(), "Lossless is unavailable while cropped");

    state.set_crop(200, 200, 205, 205);
    assert_eq!(
        state.crop(),
        CropRect::new(90, 40, 10, 10),
        "no overlap: ignored"
    );

    // A box dragged past the left edge keeps only the part inside.
    state.set_crop(-10, 5, 20, 25);
    assert_eq!(state.crop(), CropRect::new(0, 5, 20, 20));

    state.reset_crop();
    assert!(!state.is_transformed());
    assert!(state.reencode(), "the mode stays");
    state.set_lossless();
    assert!(!state.reencode());

    state.set_output_width(50);
    assert_eq!(state.output_size(), (50, 25), "the aspect ratio is kept");
    assert!(state.reencode());
    state.set_output_height(100);
    assert_eq!(state.output_size(), (200, 100));
    state.set_output_width(0);
    assert_eq!(state.output_size(), (200, 100), "0 is ignored");
    state.set_output_width(1_000_000);
    assert_eq!(state.output_size(), (65_535, 65_535), "clamped");

    // Halves round to even, as `Math.Round` does: 5 * 0.5 = 2.5 rounds to 2, 7 * 0.5 = 3.5 to 4.
    state.reset_crop();
    state.set_crop(0, 0, 5, 7);
    state.set_output_width(3); // A scale of 0.6.
    assert_eq!(state.output_size(), (3, 4));
    state.scale = 0.5;
    assert_eq!(state.output_size(), (2, 4));
}

#[test]
fn the_export_request_carries_the_selection_and_size_or_asks_for_reencode() {
    let mut frames = four_colours().frames;
    frames[1] = frames[1].clone().disposal(3);
    let document = TestGif::new(4, 3, frames).document();
    let mut state = GifTrimmerState::new(&document);
    state.set_start(&document, 0.1); // Frame 1 restores the previous canvas.
    assert!(state.needs_reencode(&document));
    assert_eq!(
        state.export_request(&document),
        Some(Err(GifTrimmerError::UseReencode))
    );
    state.set_reencode();
    assert!(!state.needs_reencode(&document));
    state.set_output_width(8);
    assert_eq!(
        state.export_request(&document),
        Some(Ok(GifExportRequest {
            first_frame: 1,
            end_frame: 4,
            reencode: true,
            crop: CropRect::new(0, 0, 4, 3),
            width: 8,
            height: 6,
        }))
    );
}

// --- Time text ----------------------------------------------------------------------------------------------

#[test]
fn format_time_is_hours_minutes_seconds_and_milliseconds() {
    assert_eq!(format_time(0.0), "00:00:00.000");
    assert_eq!(format_time(0.29), "00:00:00.290");
    assert_eq!(format_time(61.5), "00:01:01.500");
    assert_eq!(format_time(3600.0 * 123.0 + 0.01), "123:00:00.010");
    assert_eq!(format_time(-4.0), "00:00:00.000");
    assert_eq!(format_time(f64::NAN), "00:00:00.000");
}

#[test]
fn parse_time_accepts_only_hours_minutes_and_seconds() {
    assert_eq!(parse_time("00:00:01.5"), Some(1.5));
    assert_eq!(parse_time("  1:02:03  "), Some(3723.0));
    assert_eq!(parse_time("0:0:.5"), Some(0.5));
    assert_eq!(parse_time("0:0:5."), Some(5.0));
    assert_eq!(parse_time("10:59:59.999"), Some(39599.999));
    for bad in [
        "",
        "1:2",
        "1:2:3:4",
        "1:60:00",
        "1:00:60",
        "-1:00:00",
        "1:+2:00",
        "1:2:3e1",
        "1:2:1.2.3",
        "1: 2:3",
        "a:0:0",
        "0:0:.",
        "99999999999:0:0",
    ] {
        assert_eq!(parse_time(bad), None, "{bad:?}");
    }
}

// --- Regressions from review ------------------------------------------------------------------------------

/// A full-screen opaque frame that restores the canvas before it (disposal 3), between a blue background and
/// a green patch: the patch shows over blue, not over the restoring frame's blank start.
fn restore_after_full_frame() -> TestGif {
    TestGif::new(
        2,
        2,
        vec![
            TestFrame::solid(2, 2, BLUE, 10),
            TestFrame::solid(2, 2, RED, 10).disposal(3),
            TestFrame::patch(0, 0, 1, 1, GREEN, 10),
            TestFrame::solid(2, 2, BLACK, 10).disposal(3),
            TestFrame::patch(1, 1, 1, 1, RED, 10).disposal(3),
            TestFrame::patch(1, 0, 1, 1, GREEN, 10),
        ],
    )
}

fn expected_restore_frames() -> Vec<Vec<Rgba<u8>>> {
    let (b, r, g, k) = (rgba(BLUE), rgba(RED), rgba(GREEN), rgba(BLACK));
    vec![
        vec![b, b, b, b],
        vec![r, r, r, r],
        vec![g, b, b, b],
        vec![k, k, k, k],
        // Frame 3 restored first, then the red patch drawn.
        vec![g, b, b, r],
        // Frame 4 restored to what frame 3 restored: two restores in a row.
        vec![g, g, b, b],
    ]
}

#[test]
fn a_full_frame_that_restores_the_previous_canvas_is_not_a_fresh_start() {
    let gif = restore_after_full_frame();
    let expected = expected_restore_frames();
    assert_eq!(gif.document().gif.independent_start(2), 0);

    // Cold, in order, and after rendering the restoring frame itself.
    for (index, expected_frame) in expected.iter().enumerate() {
        let cold = gif.document();
        assert_eq!(
            pixels(&render(&cold, index)),
            *expected_frame,
            "cold frame {index}"
        );
    }
    let warm = gif.document();
    for index in [1, 2, 3, 4, 5, 1, 5, 2] {
        assert_eq!(
            pixels(&render(&warm, index)),
            expected[index],
            "warm frame {index}"
        );
    }
}

#[test]
fn exports_after_a_restoring_frame_keep_the_earlier_picture() {
    let folder = temp_folder("gif-trimmer", "restore-export");
    let document = document_in(&folder, &restore_after_full_frame());
    let output = folder.join("out.gif");

    // Lossless from the green patch: without the blue frame it shows something else.
    assert_eq!(
        export(&document, &output, full_request(&document, 2, 3)).unwrap(),
        GifExportOutcome::NeedsReencode
    );

    let mut request = full_request(&document, 1, 6);
    request.reencode = true;
    assert_eq!(
        export(&document, &output, request).unwrap(),
        GifExportOutcome::Saved
    );
    let saved = GifTrimmerDocument::open(&output).unwrap();
    for index in 0..5 {
        assert_eq!(
            pixels(&render(&saved, index)),
            expected_restore_frames()[index + 1]
        );
    }
}

fn pixels(image: &RgbaImage) -> Vec<Rgba<u8>> {
    image.pixels().copied().collect()
}

#[test]
fn a_cancelled_render_of_a_cached_frame_returns_nothing() {
    let document = four_colours().document();
    render(&document, 2);
    assert!(
        document
            .render_frame(2, u32::MAX, &|| true)
            .unwrap()
            .is_none()
    );
    assert!(
        document
            .render_frame(0, u32::MAX, &|| true)
            .unwrap()
            .is_none()
    );
    // The cache survived the cancelled calls.
    assert!(
        pixels(&render(&document, 3))
            .iter()
            .all(|pixel| *pixel == rgba(BLUE))
    );
}

#[test]
fn a_one_frame_cut_saves_a_one_frame_gif() {
    let folder = temp_folder("gif-trimmer", "one-frame");
    let document = document_in(&folder, &four_colours());
    for reencode in [false, true] {
        let output = folder.join(format!("out-{reencode}.gif"));
        let mut request = full_request(&document, 2, 3);
        request.reencode = reencode;
        assert_eq!(
            export(&document, &output, request).unwrap(),
            GifExportOutcome::Saved
        );
        let frames: Vec<RgbaImage> = GifDecoder::new(Cursor::new(fs::read(&output).unwrap()))
            .unwrap()
            .into_frames()
            .map(|frame| frame.unwrap().into_buffer())
            .collect();
        assert_eq!(frames.len(), 1, "reencode {reencode}");
        assert!(frames[0].pixels().all(|pixel| *pixel == rgba(GREEN)));
    }
}

#[test]
fn gif87a_and_the_animexts_loop_extension_are_read() {
    let mut gif = four_colours();
    gif.repeat = Some(7);
    let mut bytes = gif.bytes();
    bytes[..6].copy_from_slice(b"GIF87a");
    let loop_at = bytes
        .windows(11)
        .position(|window| window == b"NETSCAPE2.0")
        .unwrap();
    bytes[loop_at..loop_at + 11].copy_from_slice(b"ANIMEXTS1.0");
    let document = GifTrimmerDocument::from_bytes(PathBuf::from("x.gif"), bytes).unwrap();
    assert_eq!(document.frame_count(), 4);
    assert_eq!(document.repeat_count(), Some(7));
}

#[test]
fn canvases_over_the_memory_limit_are_refused_before_allocating() {
    // A 65535 x 65535 screen with tiny frames would need 16 GiB per canvas.
    let mut gif = TestGif::new(
        65_535,
        65_535,
        vec![
            TestFrame::patch(0, 0, 1, 1, RED, 10),
            TestFrame::patch(1, 1, 1, 1, BLUE, 10),
        ],
    );
    gif.comment = false;
    let error = GifTrimmerDocument::from_bytes(PathBuf::from("x.gif"), gif.bytes()).unwrap_err();
    assert!(error.to_string().contains("too large"), "{error}");

    let folder = temp_folder("gif-trimmer", "too-large");
    let document = document_in(&folder, &four_colours());
    let output = folder.join("out.gif");
    for (width, height) in [(65_536, 1), (30_000, 30_000)] {
        let mut request = full_request(&document, 0, 2);
        request.width = width;
        request.height = height;
        let error = export(&document, &output, request).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
    }
    assert!(!output.exists());
    assert!(leftover_temporary_files(&folder).is_empty());
}

#[test]
fn a_crop_without_scaling_is_still_sampled_like_legacy() {
    // `CropAndResize` draws through Skia with Mitchell sampling even at the same size, so the red pixel
    // between two black ones takes a little of them.
    let folder = temp_folder("gif-trimmer", "crop-sample");
    let mut strip = TestFrame::solid(3, 1, BLACK, 10);
    strip.pixels = vec![BLACK, RED, BLACK];
    let gif = TestGif::new(3, 1, vec![strip.clone(), strip]);
    let document = document_in(&folder, &gif);
    let output = folder.join("out.gif");
    let mut request = full_request(&document, 0, 2);
    request.crop = CropRect::new(1, 0, 1, 1);
    request.width = 1;
    request.height = 1;
    export(&document, &output, request).unwrap();
    let saved = GifDecoder::new(Cursor::new(fs::read(&output).unwrap()))
        .unwrap()
        .into_frames()
        .next()
        .unwrap()
        .unwrap()
        .into_buffer();
    let pixel = *saved.get_pixel(0, 0);
    assert!(pixel.0[0] < 255 && pixel.0[0] > 200, "{pixel:?}");
}

#[test]
fn cancelling_at_the_last_moment_keeps_the_existing_output() {
    let folder = temp_folder("gif-trimmer", "cancel-last");
    let gif = TestGif::new(
        4,
        4,
        vec![
            TestFrame::patch(0, 0, 2, 2, RED, 10).disposal(2),
            TestFrame::patch(2, 2, 2, 2, BLUE, 10),
            TestFrame::patch(0, 0, 1, 1, GREEN, 10),
        ],
    );
    let document = document_in(&folder, &gif);
    let output = folder.join("out.gif");
    let request = full_request(&document, 1, 3); // Validated: the most cancellation polls.

    let polls = Cell::new(0);
    let count = || {
        polls.set(polls.get() + 1);
        false
    };
    document
        .export(&output, &request, &mut |_| {}, &count)
        .unwrap();
    let total = polls.get();

    fs::write(&output, b"keep").unwrap();
    let seen = Cell::new(0);
    let cancel_on_last = || {
        seen.set(seen.get() + 1);
        seen.get() == total
    };
    let outcome = document
        .export(&output, &request, &mut |_| {}, &cancel_on_last)
        .unwrap();
    assert_eq!(outcome, GifExportOutcome::Cancelled);
    assert_eq!(fs::read(&output).unwrap(), b"keep");
    assert!(leftover_temporary_files(&folder).is_empty());
}

#[test]
fn a_render_cancelled_before_drawing_does_not_leave_a_blank_frame() {
    let document = four_colours().document(); // Every frame is full and opaque: each starts afresh.
    // Polls: render_frame's entry, compose_to's entry, then before drawing frame 2. Cancel on the third.
    let polls = Cell::new(0);
    let cancel_third = || {
        polls.set(polls.get() + 1);
        polls.get() == 3
    };
    assert!(
        document
            .render_frame(2, u32::MAX, &cancel_third)
            .unwrap()
            .is_none()
    );
    assert!(
        pixels(&render(&document, 1))
            .iter()
            .all(|pixel| *pixel == rgba(RED))
    );
    assert!(
        pixels(&render(&document, 2))
            .iter()
            .all(|pixel| *pixel == rgba(GREEN))
    );
}

#[test]
fn a_frame_that_fails_to_decode_does_not_leave_a_blank_frame() {
    let mut bytes = four_colours().bytes();
    let document = GifTrimmerDocument::from_bytes(PathBuf::from("x.gif"), bytes.clone()).unwrap();
    // Break frame 2's LZW minimum code size, keeping the block structure intact. It is the byte after the
    // 10-byte image descriptor because the test frames have no local palette.
    let image = document.gif.blocks[document.gif.frames[2].image_block];
    bytes[image.offset + 10] = 0;
    let document = GifTrimmerDocument::from_bytes(PathBuf::from("x.gif"), bytes).unwrap();
    assert!(document.render_frame(2, u32::MAX, &never).is_err());
    assert!(
        pixels(&render(&document, 1))
            .iter()
            .all(|pixel| *pixel == rgba(RED))
    );
}

#[test]
fn independent_starts_are_found_once_for_every_frame() {
    let gif = restore_after_full_frame();
    let document = gif.document();
    assert_eq!(document.gif.independent, vec![0, 0, 0, 0, 0, 0]);
    let document = disposals().document();
    assert_eq!(document.gif.independent, vec![0, 0, 0, 0, 0]);
    let mut frames = four_colours().frames;
    frames[2] = TestFrame::patch(0, 0, 1, 1, RED, 10);
    let document = TestGif::new(4, 3, frames).document();
    assert_eq!(document.gif.independent, vec![0, 1, 1, 3]);
}
