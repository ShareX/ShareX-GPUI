//! Draws what a clip sounds like, as it is heard with its volume and fades.

use crate::engine::fade;
use crate::library::Sound;
use crate::model::{gain, Clip, Project};
use sharex_media::time::Time;

/// The part of a clip that is drawn, and how large.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The time of the timeline at the left edge.
    pub from: Time,
    /// Pixels a second.
    pub zoom: f64,
    pub width: usize,
    pub height: usize,
}

/// Colours in BGRA, as the window takes them, not premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    /// From the quietest to the loudest sample.
    pub peak: [u8; 4],
    /// As loud as it is on average.
    pub body: [u8; 4],
    /// Where it is too loud for a file.
    pub over: [u8; 4],
}

/// A column of the waveform, from -1 to 1, before the clip's volume.
#[derive(Clone, Copy, Debug, Default)]
struct Column {
    min: f32,
    max: f32,
    rms: f32,
}

/// From this many pixels a sample on, each sample gets a dot.
const DOTS: f64 = 7.0;

/// Draws a clip. Gives its pixels in BGRA, clear where there is no sound.
pub fn draw(project: &Project, clip: &Clip, sound: &Sound, view: View, colors: Colors) -> Vec<u8> {
    let (width, height) = (view.width, view.height);
    let mut pixels = vec![0u8; width * height * 4];
    let channels = sound.shown_channels();
    let rows = height / channels;
    let (start, length) = (project.sample_at(clip.start), project.sample_at(clip.end()) - project.sample_at(clip.start));
    let (fade_in, fade_out) = (project.sample_at(clip.fade_in), project.sample_at(clip.fade_out));
    let volume = gain(clip.volume);
    let rate = f64::from(project.rate);
    // The clip's sample at the left edge, and how many there are to a pixel.
    let (first, step) = (view.from.seconds() * rate - start as f64, rate / view.zoom);
    for channel in 0..channels {
        let columns = columns(clip, sound, project, channel, first, step, width);
        let top = channel * rows;
        let (middle, half) = (top as f32 + rows as f32 / 2.0, rows as f32 / 2.0 - 1.0);
        for (x, column) in columns.iter().enumerate() {
            let Some(column) = column else { continue };
            let n = (first + (x as f64 + 0.5) * step) as i64;
            if n < 0 || n >= length {
                continue;
            }
            let gain = volume * fade(n, fade_in) * fade(length - 1 - n, fade_out);
            let place = |v: f32| middle - (v * gain).clamp(-1.0, 1.0) * half;
            let (high, low) = (place(column.max), place(column.min));
            // A line that can be seen, also in silence.
            let grow = ((1.2 - (low - high)) / 2.0).max(0.0);
            let mut line = |from: f32, to: f32, color: [u8; 4]| span(&mut pixels, width, x, (from.max(top as f32), to.min((top + rows) as f32)), color);
            line(high - grow, low + grow, colors.peak);
            if column.rms > 0.0 {
                line(place(column.rms.min(column.max.max(0.0))), place((-column.rms).max(column.min.min(0.0))), colors.body);
            }
            for (over, y) in [(column.max * gain > 1.0, top as f32), (column.min * gain < -1.0, (top + rows) as f32 - 3.0)] {
                if over {
                    line(y, y + 3.0, colors.over);
                }
            }
        }
        if 1.0 / step >= DOTS {
            dots(&mut pixels, (width, height), clip, sound, project, channel, (first, step), |n, v| middle - (v * volume * fade(n, fade_in) * fade(length - 1 - n, fade_out)).clamp(-1.0, 1.0) * half, length, colors.body);
        }
    }
    pixels
}

/// Where in the clip's file its sample `n` is, in samples.
fn source_at(project: &Project, clip: &Clip, n: f64) -> f64 {
    let sample = project.sample().0 as f64;
    let offset = clip.offset.0 as f64 / sample;
    if clip.reversed { offset + clip.span().0 as f64 / sample - n * clip.speed - 1.0 } else { offset + n * clip.speed }
}

/// What each pixel's column shows. `first` is the clip's sample at the left edge, and `step` how many there are to a pixel.
fn columns(clip: &Clip, sound: &Sound, project: &Project, channel: usize, first: f64, step: f64, width: usize) -> Vec<Option<Column>> {
    let source_step = step * clip.speed;
    // The end that comes first in the file.
    let left = if clip.reversed { source_at(project, clip, first + width as f64 * step) } else { source_at(project, clip, first) };
    let mut columns: Vec<Option<Column>> = if source_step >= Sound::FINEST {
        sound.peaks(channel, left, source_step, width).into_iter().map(|p| p.map(|p| Column { min: p.min, max: p.max, rms: p.rms })).collect()
    } else {
        // Few enough to read them all, with one more on each side for the lines that go there.
        let from = left.floor() as i64 - 1;
        let count = (width as f64 * source_step).ceil() as usize + 4;
        let mut samples = vec![0.0; count * 2];
        let _ = sound.read(from, &mut samples);
        let have = sound.frames();
        let value = |i: usize| samples[i.min(count - 1) * 2 + channel];
        (0..width)
            .map(|x| {
                let (a, b) = (left + x as f64 * source_step - from as f64, left + (x + 1) as f64 * source_step - from as f64);
                if from as f64 + b < 0.0 || from as f64 + a >= have as f64 {
                    return None;
                }
                // The line between the samples, from one edge of the pixel to the other.
                let at = |p: f64| {
                    let i = p.floor();
                    let part = (p - i) as f32;
                    value(i as usize) * (1.0 - part) + value(i as usize + 1) * part
                };
                let (start, end) = (at(a), at(b));
                let mut c = Column { min: start.min(end), max: start.max(end), rms: 0.0 };
                let (mut square, mut n) = (0.0, 0);
                for i in a.ceil() as usize..b.ceil() as usize {
                    let v = value(i);
                    c.min = c.min.min(v);
                    c.max = c.max.max(v);
                    square += v * v;
                    n += 1;
                }
                // Of a few samples there is no average to speak of.
                if n >= 16 {
                    c.rms = (square / n as f32).sqrt();
                }
                Some(c)
            })
            .collect()
    };
    if clip.reversed {
        columns.reverse();
    }
    columns
}

/// Draws a dot on every sample.
#[allow(clippy::too_many_arguments)]
fn dots(pixels: &mut [u8], (width, height): (usize, usize), clip: &Clip, sound: &Sound, project: &Project, channel: usize, (first, step): (f64, f64), y: impl Fn(i64, f32) -> f32, length: i64, color: [u8; 4]) {
    // At another speed the samples of the file are not those of the project.
    if clip.speed != 1.0 {
        return;
    }
    let from = first.ceil().max(0.0) as i64;
    let to = ((first + width as f64 * step) as i64 + 1).min(length);
    let mut one = [0.0; 2];
    for n in from..to {
        let _ = sound.read(source_at(project, clip, n as f64).round() as i64, &mut one);
        let (x, y) = ((n as f64 - first) / step, y(n, one[channel]));
        for x in (x - 1.5).round().max(0.0) as usize..((x + 1.5).round().max(0.0) as usize).min(width) {
            span(pixels, width, x, ((y - 1.5).max(0.0), (y + 1.5).min(height as f32)), color);
        }
    }
}

/// Fills a column from one height to another, softly at its ends, over what is there.
fn span(pixels: &mut [u8], width: usize, x: usize, (from, to): (f32, f32), color: [u8; 4]) {
    if to <= from {
        return;
    }
    for y in from as usize..(to.ceil() as usize).min(pixels.len() / 4 / width) {
        let covered = (to.min(y as f32 + 1.0) - from.max(y as f32)).clamp(0.0, 1.0) * f32::from(color[3]) / 255.0;
        let i = (y * width + x) * 4;
        let pixel = &mut pixels[i..i + 4];
        let below = f32::from(pixel[3]) / 255.0;
        let alpha = covered + below * (1.0 - covered);
        if alpha <= 0.0 {
            continue;
        }
        for c in 0..3 {
            pixel[c] = ((f32::from(color[c]) * covered + f32::from(pixel[c]) * below * (1.0 - covered)) / alpha).round() as u8;
        }
        pixel[3] = (alpha * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Id, Source};

    const COLORS: Colors = Colors { peak: [1, 1, 1, 255], body: [2, 2, 2, 255], over: [3, 3, 3, 255] };

    /// A second of sound that is loud in its first half and quiet after that.
    fn project() -> (Project, Clip, Sound) {
        let sound = Sound::new(1);
        sound.push(&(0..48_000).map(|i| (i as f32 * 0.3).sin() * if i < 24_000 { 0.8 } else { 0.2 }).collect::<Vec<_>>()).unwrap();
        let mut p = Project::default();
        let source = p.add_source(Source { id: Id(0), path: "a.wav".into(), duration: Time::from_seconds(1.0), channels: 1 });
        let track = p.add_track(String::new());
        let clip = p.new_clip(source).unwrap();
        p.insert(track, clip, Time::from_seconds(1.0));
        let clip = p.tracks[0].clips[0].clone();
        (p, clip, sound)
    }

    /// How many pixels of a column are filled.
    fn filled(pixels: &[u8], view: View, x: usize) -> usize {
        (0..view.height).filter(|y| pixels[(y * view.width + x) * 4 + 3] > 127).count()
    }

    #[test]
    fn it_is_as_high_as_it_is_loud() {
        let (p, mut clip, sound) = project();
        // The clip is from the 50th pixel to the 150th, or as much at other sizes.
        for scale in [1.0, 8.0, 60.0] {
            let view = View { from: Time::from_seconds(0.5), zoom: 100.0 * scale, width: (200.0 * scale) as usize, height: 102 };
            let at = |second: f64| ((second - 0.5) * view.zoom) as usize;
            let high = |clip: &Clip, second: f64| {
                let pixels = draw(&p, clip, &sound, view, COLORS);
                // Near the finest zoom a column is only a part of a wave.
                (at(second) - 15.min(at(second))..(at(second) + 15).min(view.width)).map(|x| filled(&pixels, view, x)).max().unwrap()
            };
            assert_eq!(high(&clip, 0.7), 0, "nothing before the clip");
            assert_eq!(high(&clip, 2.3), 0);
            if scale < 60.0 {
                assert!((75..=85).contains(&high(&clip, 1.25)) && (15..=25).contains(&high(&clip, 1.85)), "{scale}: {} {}", high(&clip, 1.25), high(&clip, 1.85));
                clip.reversed = true;
                assert!((15..=25).contains(&high(&clip, 1.25)) && (75..=85).contains(&high(&clip, 1.85)));
                clip.reversed = false;
                clip.volume = -6.0206;
                assert!((35..=45).contains(&high(&clip, 1.25)));
                clip.volume = 0.0;
                clip.fade_in = Time::from_seconds(0.5);
                assert!(high(&clip, 1.0) < 40);
                clip.fade_in = Time::ZERO;
            }
        }
    }

    #[test]
    fn single_samples_are_a_line_with_dots() {
        let (p, clip, sound) = project();
        let view = View { from: Time::from_seconds(1.1), zoom: 480_000.0, width: 300, height: 100 };
        let pixels = draw(&p, &clip, &sound, view, COLORS);
        assert!((0..300).all(|x| filled(&pixels, view, x) > 0), "the line has no holes");
        let dots = pixels.chunks(4).filter(|p| p[0] == 2 && p[3] == 255).count();
        assert!(dots >= 30 * 4, "{dots}");
    }

    #[test]
    fn what_is_too_loud_is_marked() {
        let (p, mut clip, sound) = project();
        clip.volume = 12.0;
        let view = View { from: Time::from_seconds(1.0), zoom: 100.0, width: 100, height: 60 };
        let marked = |pixels: &[u8], x: usize| pixels[x * 4] == 3;
        let pixels = draw(&p, &clip, &sound, view, COLORS);
        assert!(marked(&pixels, 20) && !marked(&pixels, 80));
    }
}
