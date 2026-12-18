//! Image splitter (`legacy/ShareX.Tools/Tools/ImageSplitter`): cut an image into a grid of pieces.
//!
//! Only the tool's logic lives here; the window is built on top. The port follows
//! `ImageSplitterViewModel.SplitImage` (`ImageSplitterViewModel.cs`) and the helper it calls,
//! `SkiaImageHelpers.SplitImage` (`legacy/ShareX.HelpersLib/Helpers/SkiaImageHelpers.Operations.cs`):
//!
//! - Piece sizes are truncated integer division: every piece is `width / columns` by
//!   `height / rows` pixels, so when the grid does not divide the image evenly the pieces of the
//!   last row and column are the same truncated size as the rest and the leftover pixels at the
//!   right and bottom edges are dropped.
//! - Piece order is row-major: the top row's pieces left to right, then each following row.
//! - Piece `i` (0-based) is written as `{file name without extension}{i + 1}.png` into the output
//!   folder, always as PNG, with no padding and no separator: `photo1.png`, `photo2.png`, ...
//! - The window's `NumericUpDown` limits rows and columns to 1..=100, and its Split button needs
//!   `rows > 1 || columns > 1` (`ImageSplitterViewModel.CanProcess`). A 1x1 grid is still a valid
//!   input to [`split_image`], which then returns the whole image as its single piece.
//!
//! One deliberate difference: a grid finer than the image (`width / columns == 0` or
//! `height / rows == 0`) makes legacy create empty 0x0 bitmaps that it then fails to save; the
//! port reports that state as an error instead of handing out empty pieces.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use image::{ImageFormat, RgbaImage};

/// The window's `NumericUpDown Minimum="1"`, for both rows and columns.
pub const MIN_GRID_COUNT: u32 = 1;

/// The window's `NumericUpDown Maximum="100"`, for both rows and columns.
pub const MAX_GRID_COUNT: u32 = 100;

/// One piece of a split, in legacy's output order: row-major, the top row first and left to right
/// within a row. The piece's position in the returned [`Vec`] is what its output name is numbered
/// from.
#[derive(Clone, Debug)]
pub struct SplitPiece {
    /// Zero-based row of the grid, top to bottom.
    pub row: u32,
    /// Zero-based column of the grid, left to right.
    pub column: u32,
    /// The piece's pixels: every piece is `width / columns` by `height / rows` pixels.
    pub image: RgbaImage,
}

/// `ImageSplitterViewModel.CanProcess`'s grid condition: splitting needs more than one piece, so
/// the tool's Split button stays disabled for a 1x1 grid even though `split_image` accepts it.
pub fn can_split_grid(rows: u32, columns: u32) -> bool {
    rows > 1 || columns > 1
}

/// `SkiaImageHelpers.SplitImage`: cut `image` into `rows` x `columns` pieces.
///
/// Piece sizes come from truncated integer division, `width / columns` and `height / rows`, so all
/// pieces are the same size and a grid that does not divide the image evenly drops the leftover
/// pixels at the right and bottom edges instead of enlarging the last row and column. The pieces
/// are returned row-major: all columns of the first row, then each following row. `rows` and
/// `columns` must each be within the window's `NumericUpDown` limits, 1 to 100.
pub fn split_image(image: &RgbaImage, rows: u32, columns: u32) -> Result<Vec<SplitPiece>> {
    if !(MIN_GRID_COUNT..=MAX_GRID_COUNT).contains(&rows)
        || !(MIN_GRID_COUNT..=MAX_GRID_COUNT).contains(&columns)
    {
        bail!(
            "rows and columns must each be between {MIN_GRID_COUNT} and {MAX_GRID_COUNT}, \
             got {rows} rows and {columns} columns"
        );
    }

    let piece_width = image.width() / columns;
    let piece_height = image.height() / rows;
    if piece_width == 0 || piece_height == 0 {
        bail!(
            "a {rows}x{columns} grid on a {}x{}px image leaves zero-size pieces; \
             the grid is finer than the image",
            image.width(),
            image.height()
        );
    }

    let mut pieces = Vec::with_capacity((rows * columns) as usize);
    for row in 0..rows {
        for column in 0..columns {
            let piece = image::imageops::crop_imm(
                image,
                column * piece_width,
                row * piece_height,
                piece_width,
                piece_height,
            )
            .to_image();
            pieces.push(SplitPiece {
                row,
                column,
                image: piece,
            });
        }
    }

    Ok(pieces)
}

/// `$"{originalFileName}{i + 1}.png"`: the name legacy writes piece `piece_index` (0-based) under,
/// always PNG, with no padding and no separator between the name and the number.
pub fn piece_file_name(original_file_path: &Path, piece_index: u32) -> String {
    // `Path.GetFileNameWithoutExtension` drops from the last dot, so a dotfile (`.hidden`) has an empty name, where
    // `Path::file_stem` keeps it whole.
    let original_file_name = crate::image_resizer::source_stem(original_file_path);
    format!("{original_file_name}{}.png", piece_index + 1)
}

/// `Path.Combine(outputFolder, ...)`: where legacy writes piece `piece_index` (0-based).
pub fn piece_output_path(
    output_folder: &Path,
    original_file_path: &Path,
    piece_index: u32,
) -> PathBuf {
    output_folder.join(piece_file_name(original_file_path, piece_index))
}

/// `ImageSplitterViewModel.SplitImage` as the window calls it: load `file_path` the way
/// `SkiaImageHelpers.LoadImage` does (with its EXIF orientation applied), then split it and write the
/// pieces as [`split_image_to_files`] does. A file that cannot be decoded writes nothing and returns an
/// empty list, like legacy's `source == null` check.
pub fn split_image_file(
    file_path: &Path,
    rows: u32,
    columns: u32,
    output_folder: &Path,
) -> Result<Vec<PathBuf>> {
    let Some(image) = crate::image_resizer::load_image(file_path) else {
        return Ok(Vec::new());
    };
    split_image_to_files(&image, file_path, rows, columns, output_folder)
}

/// `ImageSplitterViewModel.SplitImage`'s save loop: split `image` and write each piece to
/// `output_folder` as a PNG, in legacy's order and under legacy's names, returning the written
/// paths. Like legacy, the output folder must already exist (`CanProcess` checks it), so it is not
/// created here, and pieces already written stay on disk when a later one fails.
pub fn split_image_to_files(
    image: &RgbaImage,
    original_file_path: &Path,
    rows: u32,
    columns: u32,
    output_folder: &Path,
) -> Result<Vec<PathBuf>> {
    let pieces = split_image(image, rows, columns)?;
    let mut output_paths = Vec::with_capacity(pieces.len());
    for (piece_index, piece) in pieces.iter().enumerate() {
        let output_path = piece_output_path(output_folder, original_file_path, piece_index as u32);
        piece
            .image
            .save_with_format(&output_path, ImageFormat::Png)
            .with_context(|| format!("failed to write {}", output_path.display()))?;
        output_paths.push(output_path);
    }

    Ok(output_paths)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::sync::atomic::{AtomicU32, Ordering};

    use image::GenericImageView;

    use super::*;

    /// An image whose every pixel encodes its own position: R = x and G = y, so a piece's pixels
    /// prove which source region it was cut from.
    fn pattern_image(width: u32, height: u32) -> RgbaImage {
        let mut image = RgbaImage::new(width, height);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([x as u8, y as u8, 0x80, 0xFF]);
        }
        image
    }

    /// A fresh folder under the system temp dir; each test removes it when it is done.
    fn temp_output_folder() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!(
            "sharex-tools-image-splitter-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn even_split_matches_legacy_piece_sizes_order_and_pixels() {
        let image = pattern_image(8, 6);
        let pieces = split_image(&image, 2, 2).unwrap();

        assert_eq!(pieces.len(), 4);
        // Row-major order: the top row's pieces left to right, then the bottom row.
        let grid = [(0, 0), (0, 1), (1, 0), (1, 1)];
        for (piece_index, &(row, column)) in grid.iter().enumerate() {
            let piece = &pieces[piece_index];
            assert_eq!(
                (piece.row, piece.column),
                (row, column),
                "piece {piece_index}"
            );
            assert_eq!(piece.image.dimensions(), (4, 3), "piece {piece_index}");
            for y in 0..3 {
                for x in 0..4 {
                    assert_eq!(
                        piece.image.get_pixel(x, y),
                        image.get_pixel(column * 4 + x, row * 3 + y),
                        "piece {piece_index} at ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn uneven_split_truncates_piece_sizes_like_legacy() {
        // 7 / 2 = 3 and 5 / 2 = 2: legacy does not enlarge the pieces of the last row and column,
        // it drops the leftover pixels, so every piece is 3x2 and x = 6 and y = 4 land in no piece.
        let image = pattern_image(7, 5);
        let pieces = split_image(&image, 2, 2).unwrap();

        assert_eq!(pieces.len(), 4);
        for piece in &pieces {
            assert_eq!(piece.image.dimensions(), (3, 2));
        }
        let bottom_right = &pieces[3];
        assert_eq!(bottom_right.image.get_pixel(0, 0), image.get_pixel(3, 2));
        assert_eq!(bottom_right.image.get_pixel(2, 1), image.get_pixel(5, 3));
    }

    #[test]
    fn uneven_split_in_one_dimension_truncates_like_legacy() {
        // Rows only: 7 / 1 = 7 and 5 / 3 = 1, so three 7x1 pieces and two dropped rows.
        let image = pattern_image(7, 5);
        let pieces = split_image(&image, 3, 1).unwrap();
        assert_eq!(pieces.len(), 3);
        for piece in &pieces {
            assert_eq!(piece.image.dimensions(), (7, 1));
        }
        assert_eq!(pieces[2].image.get_pixel(4, 0), image.get_pixel(4, 2));

        // Columns only: 5 / 3 = 1 and 4 / 1 = 4, so three 1x4 pieces and two dropped columns.
        let image = pattern_image(5, 4);
        let pieces = split_image(&image, 1, 3).unwrap();
        assert_eq!(pieces.len(), 3);
        for piece in &pieces {
            assert_eq!(piece.image.dimensions(), (1, 4));
        }
        assert_eq!(pieces[2].image.get_pixel(0, 3), image.get_pixel(2, 3));
    }

    #[test]
    fn one_by_one_grid_returns_the_whole_image_but_the_tool_refuses_it() {
        let image = pattern_image(4, 3);
        let pieces = split_image(&image, 1, 1).unwrap();

        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].row, pieces[0].column), (0, 0));
        assert_eq!(pieces[0].image.dimensions(), (4, 3));
        assert_eq!(pieces[0].image.as_raw(), image.as_raw());

        // `CanProcess`: the Split button needs more than one piece, so the tool never runs a 1x1.
        assert!(!can_split_grid(1, 1));
        assert!(can_split_grid(1, 2));
        assert!(can_split_grid(2, 1));
        assert!(can_split_grid(2, 2));
    }

    #[test]
    fn grid_counts_outside_the_windows_limits_are_rejected() {
        let image = pattern_image(100, 100);
        for (rows, columns) in [
            (0, 1),
            (1, 0),
            (0, 0),
            (101, 1),
            (1, 101),
            (101, 101),
            (500, 2),
        ] {
            let error = split_image(&image, rows, columns).unwrap_err().to_string();
            assert!(
                error.contains("between 1 and 100"),
                "grid {rows}x{columns}: {error}"
            );
        }

        // 1 and 100 are the window's own minimum and maximum, so both stay accepted.
        let pieces = split_image(&image, 100, 100).unwrap();
        assert_eq!(pieces.len(), 10_000);
        assert_eq!((pieces[9_999].row, pieces[9_999].column), (99, 99));
        assert_eq!(pieces[9_999].image.dimensions(), (1, 1));
        assert_eq!(pieces[9_999].image.get_pixel(0, 0), image.get_pixel(99, 99));
    }

    #[test]
    fn a_grid_finer_than_the_image_is_an_error() {
        // Legacy builds empty 0x0 bitmaps here and fails while saving them; the port reports it.
        let image = pattern_image(2, 2);
        let error = split_image(&image, 1, 5).unwrap_err().to_string();
        assert!(error.contains("zero-size pieces"), "{error}");
        let error = split_image(&image, 5, 1).unwrap_err().to_string();
        assert!(error.contains("zero-size pieces"), "{error}");
    }

    #[test]
    fn piece_file_names_match_legacy() {
        let original = Path::new("/home/mike/Pictures/photo.png");

        // $"{originalFileName}{i + 1}.png": 1-based, no padding, no separator, always PNG.
        assert_eq!(piece_file_name(original, 0), "photo1.png");
        assert_eq!(piece_file_name(original, 1), "photo2.png");
        assert_eq!(piece_file_name(original, 9), "photo10.png");
        assert_eq!(piece_file_name(original, 9_999), "photo10000.png");

        // `Path.GetFileNameWithoutExtension` keeps every dot but the last.
        assert_eq!(
            piece_file_name(Path::new("archive.tar.gz"), 0),
            "archive.tar1.png"
        );
        assert_eq!(
            piece_file_name(Path::new("no_extension"), 2),
            "no_extension3.png"
        );
        // A dotfile's whole name is its extension (#147).
        assert_eq!(piece_file_name(Path::new("/pics/.hidden"), 0), "1.png");
        assert_eq!(piece_file_name(Path::new(".hidden.png"), 0), ".hidden1.png");

        // `Path.Combine(outputFolder, ...)`.
        let path = piece_output_path(Path::new("/out"), original, 3);
        assert_eq!(path.file_name(), Some(OsStr::new("photo4.png")));
        assert_eq!(path.parent(), Some(Path::new("/out")));
    }

    #[test]
    fn split_image_to_files_writes_pngs_with_legacy_names() {
        let image = pattern_image(4, 2);
        let output_folder = temp_output_folder();
        let original = Path::new("banner.png");

        let paths = split_image_to_files(&image, original, 1, 2, &output_folder).unwrap();

        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], output_folder.join("banner1.png"));
        assert_eq!(paths[1], output_folder.join("banner2.png"));
        for (piece_index, path) in paths.iter().enumerate() {
            let piece = image::open(path).unwrap();
            assert_eq!(piece.dimensions(), (2, 2), "piece {piece_index}");
            let piece = piece.to_rgba8();
            for y in 0..2 {
                for x in 0..2 {
                    assert_eq!(
                        piece.get_pixel(x, y),
                        image.get_pixel(piece_index as u32 * 2 + x, y),
                        "piece {piece_index} at ({x}, {y})"
                    );
                }
            }
        }

        // A grid outside the window's limits never reaches the disk.
        let before = std::fs::read_dir(&output_folder).unwrap().count();
        assert!(split_image_to_files(&image, original, 0, 2, &output_folder).is_err());
        assert_eq!(std::fs::read_dir(&output_folder).unwrap().count(), before);

        let _ = std::fs::remove_dir_all(&output_folder);
    }

    #[test]
    fn split_image_file_loads_the_file_and_skips_what_it_cannot_decode() {
        let output_folder = temp_output_folder();
        let source_folder = temp_output_folder();
        let source = source_folder.join("tiles.png");
        let image = pattern_image(6, 4);
        image.save_with_format(&source, ImageFormat::Png).unwrap();

        let paths = split_image_file(&source, 2, 3, &output_folder).unwrap();
        assert_eq!(paths.len(), 6);
        assert_eq!(paths[0], output_folder.join("tiles1.png"));
        assert_eq!(paths[5], output_folder.join("tiles6.png"));
        let last = image::open(&paths[5]).unwrap().to_rgba8();
        assert_eq!(last.dimensions(), (2, 2));
        assert_eq!(last.get_pixel(0, 0), image.get_pixel(4, 2));

        // Legacy's `LoadImage` returns null for a file it cannot decode, and nothing is written.
        let broken = source_folder.join("broken.png");
        std::fs::write(&broken, b"not an image").unwrap();
        let before = std::fs::read_dir(&output_folder).unwrap().count();
        assert!(
            split_image_file(&broken, 2, 2, &output_folder)
                .unwrap()
                .is_empty()
        );
        assert!(
            split_image_file(&source_folder.join("missing.png"), 2, 2, &output_folder)
                .unwrap()
                .is_empty()
        );
        assert_eq!(std::fs::read_dir(&output_folder).unwrap().count(), before);

        let _ = std::fs::remove_dir_all(&output_folder);
        let _ = std::fs::remove_dir_all(&source_folder);
    }
}
