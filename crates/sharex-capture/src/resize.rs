//! Scaling a monitor's picture to its place on the desktop, where monitors have different scales.

use image::RgbaImage;
use rayon::prelude::*;

/// The pixels `image::imageops::resize` gives with `FilterType::Triangle`, bit for bit, made a row at a time on all
/// cores. `image` works on one core and keeps the whole picture as floats in between (265 MB for a 4K monitor shown at
/// twice its size), which took seconds; this keeps one row per thread.
pub(crate) fn triangle(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (source_width, source_height) = source.dimensions();
    let mut out = RgbaImage::new(width, height);
    if source_width == 0 || source_height == 0 || width == 0 || height == 0 {
        return out;
    }
    if (source_width, source_height) == (width, height) {
        return source.clone();
    }
    let rows = weights(source_height, height);
    let columns = weights(source_width, width);
    let stride = source_width as usize * 4;
    let pixels = source.as_raw();
    out.par_chunks_exact_mut(width as usize * 4).zip(rows.par_iter()).for_each_init(
        || vec![[0f32; 4]; source_width as usize],
        |mixed, (line, row)| {
            mixed.fill([0.0; 4]);
            for (i, &weight) in row.weights.iter().enumerate() {
                let from = (row.first + i) * stride;
                for (sum, pixel) in mixed.iter_mut().zip(pixels[from..from + stride].as_chunks::<4>().0) {
                    for (sum, &value) in sum.iter_mut().zip(pixel) {
                        *sum += f32::from(value) * weight;
                    }
                }
            }
            for (pixel, column) in line.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                let mut sum = [0f32; 4];
                for (mixed, &weight) in mixed[column.first..].iter().zip(&column.weights) {
                    for (sum, &value) in sum.iter_mut().zip(mixed) {
                        *sum += value * weight;
                    }
                }
                *pixel = sum.map(nearest);
            }
        },
    );
    out
}

/// The source rows (or columns) one output row is mixed from.
struct Mix {
    first: usize,
    weights: Vec<f32>,
}

/// `image`'s own arithmetic, in its order: the sums must round the same way.
fn weights(source: u32, target: u32) -> Vec<Mix> {
    let ratio = source as f32 / target as f32;
    let reach = ratio.max(1.0);
    (0..target)
        .map(|out| {
            let center = (out as f32 + 0.5) * ratio;
            let first = ((center - reach).floor() as i64).clamp(0, i64::from(source) - 1);
            let end = ((center + reach).ceil() as i64).clamp(first + 1, i64::from(source));
            let center = center - 0.5;
            let mut weights: Vec<f32> = (first..end).map(|i| (1.0 - ((i as f32 - center) / reach).abs()).max(0.0)).collect();
            let sum: f32 = weights.iter().fold(0.0, |sum, w| sum + w);
            weights.iter_mut().for_each(|w| *w /= sum);
            Mix { first: first as usize, weights }
        })
        .collect()
}

/// `value` rounded half up, as `f32::round` does for a channel, without its library call on processors before SSE 4.1.
fn nearest(value: f32) -> u8 {
    let value = value.clamp(0.0, 255.0);
    let whole = value as u8;
    whole + u8::from(value - f32::from(whole) >= 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::FilterType;

    fn noise(width: u32, height: u32) -> RgbaImage {
        let mut seed = 0x2545_f491_u32;
        RgbaImage::from_fn(width, height, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            image::Rgba(seed.to_le_bytes())
        })
    }

    #[test]
    fn every_pixel_is_the_one_image_gives() {
        for (from, to) in [
            ((64, 40), (128, 80)),   // scale 1 beside 2
            ((60, 44), (75, 55)),    // 1 beside 1.25
            ((57, 33), (86, 50)),    // 1 beside 1.5, rounded
            ((50, 30), (83, 50)),    // 1.5 beside 2.5
            ((61, 47), (62, 47)),    // one dimension, by a pixel
            ((128, 80), (50, 31)),   // smaller
            ((40, 90), (90, 40)),    // one up, one down
            ((1, 1), (7, 5)),
            ((9, 7), (1, 1)),
        ] {
            let source = noise(from.0, from.1);
            let expected = image::imageops::resize(&source, to.0, to.1, FilterType::Triangle);
            assert!(triangle(&source, to.0, to.1) == expected, "{from:?} to {to:?}");
        }
    }

    #[test]
    fn an_unchanged_or_empty_size_is_safe() {
        let source = noise(5, 4);
        assert!(triangle(&source, 5, 4) == source);
        assert_eq!(triangle(&source, 0, 4).dimensions(), (0, 4));
        assert_eq!(triangle(&RgbaImage::new(0, 0), 3, 2).dimensions(), (3, 2));
    }

    #[test]
    fn channels_round_half_up() {
        for value in [0.0, 0.499_999_97, 0.5, 1.5, 2.5, 254.499_98, 254.5, 255.0] {
            assert_eq!(nearest(value), value.round() as u8, "{value}");
        }
        assert_eq!((nearest(-3.0), nearest(300.0)), (0, 255));
    }
}
