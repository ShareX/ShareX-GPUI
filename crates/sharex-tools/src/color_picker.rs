//! Color picker (`ShareX.HelpersLib.ColorPickerWindow` and `AdvancedColorPickerControl`): the color box and slider in
//! their six draw styles, what a press on them picks, where their markers go, and the window's color state (current and
//! previous color, recent colors). The window itself is in `sharex-app`.

use sharex_imaging::color_convert::Hsb;

/// The slider's width, and `AdvancedColorPickerControl.Gap`.
pub const SLIDER_WIDTH: f64 = 22.0;
pub const GAP: f64 = 12.0;
/// `HelpersOptions.RecentColorsMax`.
pub const RECENT_COLORS_MAX: usize = 32;

/// `DrawStyle`, in the Color mode combo box's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrawStyle {
    #[default]
    Hue,
    Saturation,
    Brightness,
    Red,
    Green,
    Blue,
}

impl DrawStyle {
    pub const ALL: [DrawStyle; 6] = [DrawStyle::Hue, DrawStyle::Saturation, DrawStyle::Brightness, DrawStyle::Red, DrawStyle::Green, DrawStyle::Blue];

    /// `OnPickerModeChanged`.
    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

/// `ToByte`.
fn to_byte(v: f64) -> u8 {
    (clamp01(v) * 255.0).round_ties_even().clamp(0.0, 255.0) as u8
}

/// `FromHsv`: the control's own HSV conversion (not `ColorHelpers.HSBToColor`).
pub fn from_hsv(hue: f64, saturation: f64, value: f64, alpha: u8) -> [u8; 4] {
    let hue = ((hue % 1.0) + 1.0) % 1.0;
    let (s, v) = (clamp01(saturation), clamp01(value));
    let scaled = hue * 6.0;
    let sector = (scaled.floor() as i64).rem_euclid(6);
    let f = scaled - scaled.floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [to_byte(r), to_byte(g), to_byte(b), alpha]
}

/// `GetRegions`: the box and the slider, as (x, width), both the control's full height.
pub fn regions(width: f64) -> ((f64, f64), (f64, f64)) {
    let box_width = (width - SLIDER_WIDTH - GAP).max(1.0);
    ((0.0, box_width), (box_width + GAP, SLIDER_WIDTH))
}

/// `GetPixelColor`: the box's or the slider's color at `x`, `y` (0..1 across and down), for the selected color.
pub fn pixel_color(style: DrawStyle, slider: bool, x: f64, y: f64, selected: [u8; 4]) -> [u8; 3] {
    pixel_color_hsb(style, slider, x, y, selected, Hsb::from_rgba(selected))
}

/// `CreateBitmap`: the box or the slider as opaque RGBA pixels, `width` x `height`.
pub fn render(style: DrawStyle, slider: bool, width: u32, height: u32, selected: [u8; 4]) -> Vec<u8> {
    let (w, h) = (width.max(1), height.max(1));
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    let hsb = Hsb::from_rgba(selected);
    for py in 0..h {
        let ny = f64::from(py) / f64::from((h - 1).max(1));
        for px in 0..w {
            let nx = f64::from(px) / f64::from((w - 1).max(1));
            let c = pixel_color_hsb(style, slider, nx, ny, selected, hsb);
            out.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    out
}

fn pixel_color_hsb(style: DrawStyle, slider: bool, x: f64, y: f64, selected: [u8; 4], hsb: Hsb) -> [u8; 3] {
    let [r, g, b, _] = selected;
    let c = match (slider, style) {
        (true, DrawStyle::Hue) => from_hsv(1.0 - y, 1.0, 1.0, 255),
        (true, DrawStyle::Saturation) => from_hsv(hsb.hue, 1.0 - y, hsb.brightness, 255),
        (true, DrawStyle::Brightness) => from_hsv(hsb.hue, hsb.saturation, 1.0 - y, 255),
        (true, DrawStyle::Red) => [to_byte(1.0 - y), g, b, 255],
        (true, DrawStyle::Green) => [r, to_byte(1.0 - y), b, 255],
        (true, DrawStyle::Blue) => [r, g, to_byte(1.0 - y), 255],
        (false, DrawStyle::Hue) => from_hsv(hsb.hue, x, 1.0 - y, 255),
        (false, DrawStyle::Saturation) => from_hsv(x, hsb.saturation, 1.0 - y, 255),
        (false, DrawStyle::Brightness) => from_hsv(x, 1.0 - y, hsb.brightness, 255),
        (false, DrawStyle::Red) => [r, to_byte(1.0 - y), to_byte(x), 255],
        (false, DrawStyle::Green) => [to_byte(1.0 - y), g, to_byte(x), 255],
        (false, DrawStyle::Blue) => [to_byte(x), to_byte(1.0 - y), b, 255],
    };
    [c[0], c[1], c[2]]
}

/// `UpdateFromPointer`: the color a press or drag at `point` picks, `slider` when the press started on the slider.
/// `size` is the control's size; the point may be outside it (a drag), and is clamped.
pub fn color_at(style: DrawStyle, slider: bool, point: (f64, f64), size: (f64, f64), selected: [u8; 4]) -> [u8; 4] {
    let ((bx, bw), _) = regions(size.0);
    let x = clamp01((point.0 - bx) / (bw - 1.0).max(1.0));
    // The box and the slider are both the control's full height.
    let y = clamp01(point.1 / (size.1 - 1.0).max(1.0));
    let hsb = Hsb::from_rgba(selected);
    if style == DrawStyle::Hue && slider {
        // The slider shows the hues at their fullest, but a pick keeps the selected color's saturation and brightness.
        return from_hsv(1.0 - y, hsb.saturation, hsb.brightness, selected[3]);
    }
    let [r, g, b] = pixel_color_hsb(style, slider, x, y, selected, hsb);
    [r, g, b, selected[3]]
}

/// `GetBoxPoint`: the box marker's centre, in the control's coordinates.
pub fn box_point(style: DrawStyle, size: (f64, f64), selected: [u8; 4]) -> (f64, f64) {
    let ((bx, bw), _) = regions(size.0);
    let h = size.1;
    let hsb = Hsb::from_rgba(selected);
    let ch = |i: usize| f64::from(selected[i]) / 255.0;
    let (x, y) = match style {
        DrawStyle::Hue => (hsb.saturation, 1.0 - hsb.brightness),
        DrawStyle::Saturation => (hsb.hue, 1.0 - hsb.brightness),
        DrawStyle::Brightness => (hsb.hue, 1.0 - hsb.saturation),
        DrawStyle::Red => (ch(2), 1.0 - ch(1)),
        DrawStyle::Green => (ch(2), 1.0 - ch(0)),
        DrawStyle::Blue => (ch(0), 1.0 - ch(1)),
    };
    (bx + x * bw, y * h)
}

/// `GetSliderY`: the slider marker's centre line.
pub fn slider_y(style: DrawStyle, height: f64, selected: [u8; 4]) -> f64 {
    let hsb = Hsb::from_rgba(selected);
    let v = match style {
        DrawStyle::Hue => hsb.hue,
        DrawStyle::Saturation => hsb.saturation,
        DrawStyle::Brightness => hsb.brightness,
        DrawStyle::Red => f64::from(selected[0]) / 255.0,
        DrawStyle::Green => f64::from(selected[1]) / 255.0,
        DrawStyle::Blue => f64::from(selected[2]) / 255.0,
    };
    (1.0 - v) * height
}

/// How many colors [`shades`] and [`harmony`] give: the same number on both sides of the middle one.
pub const RELATED: usize = 11;

/// `color` from dark to light, itself in the middle: mixed with black before it and with white after it.
pub fn shades(color: [u8; 4]) -> [[u8; 4]; RELATED] {
    let middle = RELATED / 2;
    std::array::from_fn(|n| {
        let (toward, steps) = if n < middle { (0.0, middle - n) } else { (255.0, n - middle) };
        let share = steps as f64 / (middle + 1) as f64;
        let mix = |v: u8| (f64::from(v) + (toward - f64::from(v)) * share).round() as u8;
        [mix(color[0]), mix(color[1]), mix(color[2]), color[3]]
    })
}

/// The other hues of the color wheel in steps of 30 degrees from `color`, as light and strong as it is: the complementary
/// color in the middle, and those beside `color` on the wheel at the ends.
pub fn harmony(color: [u8; 4]) -> [[u8; 4]; RELATED] {
    let hsb = Hsb::from_rgba(color);
    std::array::from_fn(|n| from_hsv(hsb.hue + (n + 1) as f64 / 12.0, hsb.saturation, hsb.brightness, color[3]))
}

/// `AddRecentColor`: to the front, without a duplicate, at most [`RECENT_COLORS_MAX`].
pub fn add_recent_color(recent: &mut Vec<[u8; 4]>, color: [u8; 4]) {
    recent.retain(|c| *c != color);
    recent.insert(0, color);
    recent.truncate(RECENT_COLORS_MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_matches_the_control() {
        assert_eq!(from_hsv(0.0, 1.0, 1.0, 9), [255, 0, 0, 9]);
        assert_eq!(from_hsv(1.0 / 3.0, 1.0, 1.0, 255), [0, 255, 0, 255]);
        assert_eq!(from_hsv(1.0, 1.0, 1.0, 255), [255, 0, 0, 255]);
        assert_eq!(from_hsv(-0.5, 0.0, 0.5, 255), [128, 128, 128, 255]);
    }

    #[test]
    fn the_box_and_slider_split_the_width() {
        assert_eq!(regions(334.0), ((0.0, 300.0), (312.0, 22.0)));
    }

    #[test]
    fn a_press_picks_from_the_box_or_the_slider() {
        let red = [255, 0, 0, 200];
        let size = (334.0, 300.0);
        // Hue mode: the box is saturation across and brightness down; the top-left corner is white.
        assert_eq!(color_at(DrawStyle::Hue, false, (0.0, 0.0), size, red), [255, 255, 255, 200]);
        assert_eq!(color_at(DrawStyle::Hue, false, (299.0, 299.0), size, red), [0, 0, 0, 200]);
        // Dragged past the edge, the point is clamped.
        assert_eq!(color_at(DrawStyle::Hue, false, (900.0, -40.0), size, red), [255, 0, 0, 200]);
        // The slider is the hue, red at both ends.
        assert_eq!(color_at(DrawStyle::Hue, true, (320.0, 299.0), size, red), [255, 0, 0, 200]);
        // Red mode: the slider sets red, the box blue across and green up.
        assert_eq!(color_at(DrawStyle::Red, true, (320.0, 299.0), size, [10, 20, 30, 255]), [0, 20, 30, 255]);
        assert_eq!(color_at(DrawStyle::Red, false, (299.0, 0.0), size, [10, 20, 30, 255]), [10, 255, 255, 255]);
    }

    #[test]
    fn markers_follow_the_color() {
        let size = (334.0, 300.0);
        assert_eq!(box_point(DrawStyle::Hue, size, [255, 0, 0, 255]), (300.0, 0.0));
        assert_eq!(box_point(DrawStyle::Blue, size, [0, 255, 0, 255]), (0.0, 0.0));
        assert_eq!(slider_y(DrawStyle::Red, 300.0, [0, 0, 0, 255]), 300.0);
        assert_eq!(slider_y(DrawStyle::Hue, 300.0, [255, 0, 0, 255]), 300.0);
    }

    #[test]
    fn rendered_pixels_match_pixel_color() {
        let sel = [40, 120, 200, 255];
        for style in DrawStyle::ALL {
            for slider in [false, true] {
                let px = render(style, slider, 5, 4, sel);
                let at = |x: u32, y: u32| {
                    let i = ((y * 5 + x) * 4) as usize;
                    [px[i], px[i + 1], px[i + 2]]
                };
                assert_eq!(at(3, 2), pixel_color(style, slider, 3.0 / 4.0, 2.0 / 3.0, sel), "{style:?} {slider}");
            }
        }
    }

    #[test]
    fn related_colors_are_around_the_middle() {
        let shades = shades([255, 0, 120, 200]);
        assert_eq!((shades[0], shades[5], shades[10]), ([43, 0, 20, 200], [255, 0, 120, 200], [255, 213, 233, 200]));
        let harmony = harmony([255, 0, 0, 200]);
        assert_eq!((harmony[3], harmony[5], harmony[7]), ([0, 255, 0, 200], [0, 255, 255, 200], [0, 0, 255, 200]));
    }

    #[test]
    fn recent_colors_move_to_the_front() {
        let mut recent = vec![[1, 1, 1, 255], [2, 2, 2, 255]];
        add_recent_color(&mut recent, [2, 2, 2, 255]);
        assert_eq!(recent, vec![[2, 2, 2, 255], [1, 1, 1, 255]]);
        for i in 0..40 {
            add_recent_color(&mut recent, [i, 0, 0, 255]);
        }
        assert_eq!(recent.len(), RECENT_COLORS_MAX);
        assert_eq!(recent[0], [39, 0, 0, 255]);
    }
}
