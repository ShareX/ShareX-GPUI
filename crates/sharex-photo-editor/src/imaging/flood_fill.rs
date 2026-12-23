//! Colour-similarity selection (`Imaging/FloodFill.cs`), used by the Magic Wand, the Paint Bucket, the Magic Eraser,
//! Select > Grow, Similar and Color Range, and Replace Color.

use tiny_skia::Pixmap;

use crate::color::{self, Color};
use crate::imaging::adjustments::rows_per_chunk;
use crate::imaging::color_math::{self as cm, clamp, max_nan};
use crate::imaging::par_chunks_mut;
use crate::surface::{Mask, MaskData, pixel};

/// `FloodFill.Select`: a mask of the pixels within `tolerance` (0..255, the largest channel difference) of the seed
/// pixel's colour, only those connected to it when `contiguous`. Empty when the seed is outside the image.
pub fn select(source: &Pixmap, seed_x: i32, seed_y: i32, tolerance: i32, contiguous: bool, anti_alias: bool) -> Mask {
    let (width, height) = (source.width() as i32, source.height() as i32);
    if seed_x < 0 || seed_y < 0 || seed_x >= width || seed_y >= height {
        return Mask::new(width, height, 0);
    }
    let seed = pixel(source, seed_x, seed_y);
    select_color(source, seed, tolerance, contiguous.then_some((seed_x, seed_y)), anti_alias)
}

/// `FloodFill.SelectColor`: a mask of the pixels within `tolerance` of a premultiplied colour, either all of them or,
/// with a seed, those a scanline flood fill reaches from it. The seed must be inside the image.
pub fn select_color(source: &Pixmap, color: u32, tolerance: i32, seed: Option<(i32, i32)>, anti_alias: bool) -> Mask {
    let (width, height) = (source.width() as i32, source.height() as i32);
    let mut mask = Mask::new(width, height, 0);
    let seed_color = unpremul(color);
    let data = source.data();
    let w = width as usize;
    let matches = |x: i32, y: i32| {
        let i = (y as usize * w + x as usize) * 4;
        cm::distance(unpremul(color::load(&data[i..i + 4])), seed_color) <= tolerance
    };
    let m = mask.make_mut().data_mut();
    if let Some((sx, sy)) = seed {
        // Scanline flood fill.
        let mut visited = vec![false; w * height as usize];
        let at = |x: i32, y: i32| y as usize * w + x as usize;
        let mut stack = vec![(sx, sy)];
        while let Some((x, y)) = stack.pop() {
            if visited[at(x, y)] || !matches(x, y) {
                continue;
            }
            let (mut left, mut right) = (x, x);
            while left > 0 && !visited[at(left - 1, y)] && matches(left - 1, y) {
                left -= 1;
            }
            while right < width - 1 && !visited[at(right + 1, y)] && matches(right + 1, y) {
                right += 1;
            }
            for i in left..=right {
                visited[at(i, y)] = true;
                m[at(i, y)] = 255;
                if y > 0 && !visited[at(i, y - 1)] && matches(i, y - 1) {
                    stack.push((i, y - 1));
                }
                if y < height - 1 && !visited[at(i, y + 1)] && matches(i, y + 1) {
                    stack.push((i, y + 1));
                }
            }
        }
    } else {
        par_chunks_mut(m, w * rows_per_chunk(height), |start, chunk| {
            for (i, v) in chunk.iter_mut().enumerate() {
                let i = (start + i) as i32;
                if matches(i % width, i / width) {
                    *v = 255;
                }
            }
        });
    }
    if anti_alias {
        antialias_edges(mask.make_mut());
    }
    mask
}

/// `FloodFill.AntialiasEdges`: softens the stair steps of a binary mask with a small blur on the boundary. Straight
/// horizontal and vertical edges, right-angle corners and lone diagonal contacts stay as they are.
pub fn antialias_edges(mask: &mut MaskData) {
    let (width, height) = (mask.width(), mask.height());
    let copy = mask.data().to_vec();
    let m = mask.data_mut();
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut count) = (0i32, 0i32);
            let (mut different, mut bit) = (0i32, 0);
            let center = copy[(y * width + x) as usize];
            for dy in -1..=1 {
                let ny = y + dy;
                for dx in -1..=1 {
                    let nx = x + dx;
                    if !(ny < 0 || ny >= height || nx < 0 || nx >= width) {
                        let v = copy[(ny * width + nx) as usize];
                        if v != center {
                            different |= 1 << bit;
                        }
                        sum += v as i32;
                        count += 1;
                    }
                    bit += 1;
                }
            }
            // Neighbour bits: 0 1 2 / 3 4 5 / 6 7 8 (row by row, 4 is the pixel itself).
            let straight = (different & !0b000000111) == 0
                || (different & !0b111000000) == 0
                || (different & !0b001001001) == 0
                || (different & !0b100100100) == 0
                || matches!(different, 0b001001111 | 0b100100111 | 0b111001001 | 0b111100100);
            if different != 0 && !straight {
                m[(y * width + x) as usize] = ((sum + center as i32 * count) / (count * 2)) as u8;
            }
        }
    }
}

/// `Unpremul`: a premultiplied pixel's straight colour, by integer division.
fn unpremul(p: u32) -> u32 {
    let a = p >> 24;
    if a == 0 {
        return 0;
    }
    if a == 255 {
        return p;
    }
    let r = (((p >> 16) & 0xFF) * 255 / a).min(255);
    let g = (((p >> 8) & 0xFF) * 255 / a).min(255);
    let b = ((p & 0xFF) * 255 / a).min(255);
    (a << 24) | (r << 16) | (g << 8) | b
}

/// `FloodFill.ColorRange` (Select > Color Range): every pixel's closeness to the nearest sample colour within a
/// fuzziness range (at least 1), as a mask.
pub fn color_range(source: &Pixmap, samples: &[Color], fuzziness: f32) -> Mask {
    let (width, height) = (source.width() as i32, source.height() as i32);
    let range = max_nan(1.0, fuzziness);
    let mut data = vec![0u8; width as usize * height as usize];
    let pixels = source.data();
    par_chunks_mut(&mut data, width as usize * rows_per_chunk(height), |start, chunk| {
        for (i, v) in chunk.iter_mut().enumerate() {
            let at = (start + i) * 4;
            let (r, g, b, _) = cm::unpack(color::load(&pixels[at..at + 4]));
            *v = (color_coverage(r, g, b, samples, range) * 255.0) as u8;
        }
    });
    Mask::from_data(width, height, data)
}

/// `FloodFill.ColorCoverage`: 1 for a colour that matches the nearest sample, falling to 0 at `range` (in 0..255
/// steps, the root mean square of the channel differences).
pub fn color_coverage(r: f32, g: f32, b: f32, samples: &[Color], range: f32) -> f32 {
    let mut best = f32::MAX;
    for s in samples {
        let (dr, dg, db) = (r * 255.0 - s.r as f32, g * 255.0 - s.g as f32, b * 255.0 - s.b as f32);
        let d = ((dr * dr + dg * dg + db * db) / 3.0).sqrt();
        if d < best {
            best = d;
        }
    }
    clamp(1.0 - best / range, 0.0, 1.0)
}
