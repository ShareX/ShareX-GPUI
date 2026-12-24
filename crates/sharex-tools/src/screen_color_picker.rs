//! Screen color picker (`ShareX.AvaloniaUI.Windows.ScreenColorPickerWindow` and `TaskHelpers.OpenScreenColorPicker`):
//! the color and position under the pointer, the magnifier around it, where the preview goes, and the text copied
//! after a pick. The window itself is in `sharex-app`.
//!
//! The C# window reads the live screen with GDI (`BitBlt`, `GetPixel`) on Windows and picks nothing elsewhere. This
//! port reads a copy of the screen taken when the picker opens, on every platform, and its windows show that copy.

use image::RgbaImage;
use sharex_imaging::color::pixel_info;

/// `MagnifierPixelCount`: the magnifier shows this many screen pixels across and down, the pointer's in the middle.
pub const MAGNIFIER_PIXEL_COUNT: u32 = 15;
/// `PreviewOffset`: the preview's distance from the pointer, in device independent pixels.
pub const PREVIEW_OFFSET: f64 = 18.0;

/// The screen as it was when the picker opened.
pub struct FrozenScreen {
    image: RgbaImage,
    /// Desktop position of the image's top-left pixel.
    origin: (i32, i32),
}

impl FrozenScreen {
    pub fn new(image: RgbaImage, origin: (i32, i32)) -> Self {
        Self { image, origin }
    }

    /// The color of the desktop pixel at `x`, `y`, or `None` off the screen (`GetPixel` returns `CLR_INVALID`).
    pub fn color_at(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        let (ix, iy) = (i64::from(x) - i64::from(self.origin.0), i64::from(y) - i64::from(self.origin.1));
        if ix < 0 || iy < 0 || ix >= i64::from(self.image.width()) || iy >= i64::from(self.image.height()) {
            return None;
        }
        let p = self.image.get_pixel(ix as u32, iy as u32).0;
        Some([p[0], p[1], p[2]])
    }

    /// `TryUpdateMagnifier`: the 15 x 15 pixels around `x`, `y`, row by row. Pixels off the screen are black, as
    /// `BitBlt` leaves them.
    pub fn magnifier(&self, x: i32, y: i32) -> Vec<[u8; 3]> {
        let radius = (MAGNIFIER_PIXEL_COUNT / 2) as i32;
        let n = MAGNIFIER_PIXEL_COUNT as i32;
        let mut out = Vec::with_capacity((n * n) as usize);
        for dy in 0..n {
            for dx in 0..n {
                out.push(self.color_at(x - radius + dx, y - radius + dy).unwrap_or([0, 0, 0]));
            }
        }
        out
    }
}

/// `ScreenColorPickerResult`: the picked color, where it was, and whether Ctrl was held when the button went up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickResult {
    pub color: [u8; 3],
    pub position: (i32, i32),
    pub control: bool,
}

/// `ScreenColorPickerTextFormatter.Format`: the preview's info text. An empty format shows nothing.
pub fn info_text(format: &str, color: [u8; 3], position: (i32, i32)) -> String {
    if format.is_empty() {
        return String::new();
    }
    pixel_info(format, color, position.0, position.1)
}

/// `TaskHelpers.OpenScreenColorPicker`: the text copied after a pick, from `FormatCtrl` when Ctrl was held, else
/// `Format`; `None` when that format is empty, and then nothing is copied or shown. Its lines end as the system's do
/// (`Environment.NewLine`), for the programs that show a lone line feed as no line end.
pub fn copy_text(format: &str, format_ctrl: &str, result: &PickResult) -> Option<String> {
    let input = if result.control { format_ctrl } else { format };
    let text = (!input.is_empty()).then(|| pixel_info(input, result.color, result.position.0, result.position.1))?;
    Some(if cfg!(windows) { text.replace("\r\n", "\n").replace('\n', "\r\n") } else { text })
}

/// `MovePreviewNextToCursor`: the preview's top-left corner, `PREVIEW_OFFSET` right of and below the pointer, on the
/// other side where it would leave the window, and kept inside it. All in device independent pixels.
pub fn preview_position(cursor: (f64, f64), preview: (f64, f64), window: (f64, f64)) -> (f64, f64) {
    let (w, h) = (preview.0.max(1.0), preview.1.max(1.0));
    let mut x = cursor.0 + PREVIEW_OFFSET;
    let mut y = cursor.1 + PREVIEW_OFFSET;
    if x + w > window.0 {
        x = cursor.0 - w - PREVIEW_OFFSET;
    }
    if y + h > window.1 {
        y = cursor.1 - h - PREVIEW_OFFSET;
    }
    (x.clamp(0.0, (window.0 - w).max(0.0)), y.clamp(0.0, (window.1 - h).max(0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> FrozenScreen {
        // 20 x 10 pixels at desktop (-10, 5), each pixel's red its x and green its y.
        let image = RgbaImage::from_fn(20, 10, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        FrozenScreen::new(image, (-10, 5))
    }

    #[test]
    fn colors_are_read_in_desktop_coordinates() {
        let s = screen();
        assert_eq!(s.color_at(-10, 5), Some([0, 0, 7]));
        assert_eq!(s.color_at(9, 14), Some([19, 9, 7]));
        assert_eq!(s.color_at(10, 14), None);
        assert_eq!(s.color_at(-11, 5), None);
        assert_eq!(s.color_at(0, 4), None);
    }

    #[test]
    fn the_magnifier_is_centred_on_the_pointer_and_black_off_screen() {
        let s = screen();
        let m = s.magnifier(-10, 5);
        assert_eq!(m.len(), 225);
        // The middle is the pointer's pixel.
        assert_eq!(m[7 * 15 + 7], [0, 0, 7]);
        assert_eq!(m[7 * 15 + 8], [1, 0, 7]);
        assert_eq!(m[8 * 15 + 7], [0, 1, 7]);
        // Up and left of the screen's corner is off the screen.
        assert_eq!(m[0], [0, 0, 0]);
        assert_eq!(m[7 * 15 + 6], [0, 0, 0]);
    }

    #[test]
    fn the_copied_text_follows_ctrl_and_skips_empty_formats() {
        let mut r = PickResult { color: [255, 128, 0], position: (12, -3), control: false };
        assert_eq!(copy_text("$HEX", "$r255, $g255, $b255", &r).as_deref(), Some("FF8000"));
        r.control = true;
        assert_eq!(copy_text("$HEX", "$r255, $g255, $b255", &r).as_deref(), Some("255, 128, 0"));
        assert_eq!(copy_text("$HEX", "", &r), None);
        assert_eq!(copy_text("$x,$y", "$x,$y", &r).as_deref(), Some("12,-3"));
        assert_eq!(copy_text("$x$n$y", "$x$n$y", &r).as_deref(), Some(if cfg!(windows) { "12\r\n-3" } else { "12\n-3" }));
    }

    #[test]
    fn the_info_text_uses_the_formatter() {
        assert_eq!(info_text("#$HEX", [1, 2, 255], (0, 0)), "#0102FF");
        assert_eq!(info_text("", [1, 2, 3], (0, 0)), "");
    }

    #[test]
    fn the_preview_moves_to_the_other_side_at_the_edges() {
        let window = (1000.0, 800.0);
        let preview = (154.0, 198.0);
        assert_eq!(preview_position((100.0, 100.0), preview, window), (118.0, 118.0));
        // Right edge: to the left of the pointer.
        assert_eq!(preview_position((900.0, 100.0), preview, window), (900.0 - 154.0 - 18.0, 118.0));
        // Bottom edge: above it.
        assert_eq!(preview_position((100.0, 700.0), preview, window), (118.0, 700.0 - 198.0 - 18.0));
        // A corner too small for either side: kept inside.
        assert_eq!(preview_position((5.0, 5.0), preview, (160.0, 200.0)), (0.0, 0.0));
    }
}
