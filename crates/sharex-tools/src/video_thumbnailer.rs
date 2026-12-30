//! Video thumbnailer (`ShareX.Tools/Tools/VideoThumbnailer`): frames taken from a video at even (or random)
//! times with FFmpeg's libraries, saved as images, and optionally combined into one contact sheet with the video's details, the
//! frames' timestamps, shadows and borders. Port of `VideoThumbnailer` and `FFmpegCLIManager.GetVideoInfo`.

use anyhow::{Context, Result};
use image::RgbaImage;
use sharex_ffmpeg::{sys, DecodeOptions, Frame, Input, Kind, Scaler};
use sharex_imaging::effects::skia::{from_pixmap, to_pixmap};
use sharex_media::time::Time;
use sharex_media::video::VideoSource;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `VideoInfo`: what FFmpeg reports about a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoInfo {
    pub file_path: PathBuf,
    pub duration: Duration,
    /// kb/s.
    pub bitrate: i64,
    pub video_codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio_codec: String,
}

/// Loads FFmpeg's libraries, which [`take_thumbnails`] needs.
pub use sharex_ffmpeg::init as load_libraries;

/// What FFmpeg's libraries say about `video`, and how long its picture lasts: the file's length may be that of its sound.
fn read_video(video: &Path) -> Result<(VideoInfo, Duration)> {
    let mut input = Input::open(video)?;
    let stream = input.best(Kind::Video).context("the file has no picture")?.clone();
    let audio_codec = input.best(Kind::Audio).map(|s| s.codec.clone()).unwrap_or_default();
    let (duration, bit_rate) = (input.duration(), input.bit_rate());
    let length = input.length(stream.index)?.context("the video has no length")?;
    let duration = duration.unwrap_or(length);
    // A file that doesn't say its length has no bitrate either.
    let bit_rate = bit_rate.map_or_else(|| std::fs::metadata(video).map_or(0.0, |m| m.len() as f64 * 8.0 / duration), |b| b as f64);
    let info = VideoInfo {
        file_path: video.to_path_buf(),
        duration: Duration::try_from_secs_f64(duration)?,
        bitrate: (bit_rate / 1000.0) as i64,
        video_codec: stream.codec,
        width: stream.width,
        height: stream.height,
        fps: stream.frame_rate.map_or(0.0, |r| r.as_f64()),
        audio_codec,
    };
    Ok((info, Duration::try_from_secs_f64(length)?))
}

/// Saves the frame at `t` as the image `path`. False when there is none.
fn save_frame(source: &mut VideoSource, scaler: &mut Scaler, t: Duration, path: &Path) -> Result<bool> {
    let turns = source.stream().rotation / 90;
    let image = match source.picture_at(Time::from_seconds(t.as_secs_f64())) {
        Ok(picture) => upright(&picture.frame, scaler, turns)?,
        // A damaged place costs its frame, not the others.
        Err(e) => {
            log::warn!("no frame at {} s: {e:#}", format_seconds(t));
            return Ok(false);
        }
    };
    crate::image_converter::save_image(&image, path)?;
    Ok(true)
}

/// A decoded frame as an image, turned clockwise by `turns` quarters.
fn upright(frame: &Frame, scaler: &mut Scaler, turns: u32) -> Result<RgbaImage> {
    let (width, height) = (frame.width(), frame.height());
    let rgba = scaler.convert(frame, sys::AV_PIX_FMT_RGBA, width, height)?;
    let data = rgba.plane(0, height as usize).context("no picture")?;
    let pixels = data.chunks(rgba.stride(0) as usize).flat_map(|line| &line[..width as usize * 4]).copied().collect();
    let image = RgbaImage::from_raw(width, height, pixels).context("no picture")?;
    Ok(match turns % 4 {
        1 => image::imageops::rotate90(&image),
        2 => image::imageops::rotate180(&image),
        3 => image::imageops::rotate270(&image),
        _ => image,
    })
}

/// `"0.##"`.
fn format_fps(fps: f64) -> String {
    let s = format!("{fps:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// `TimeSpan.ToString(@"hh\:mm\:s")`: the seconds without padding, as ShareX writes them.
pub fn format_duration_summary(d: Duration) -> String {
    let total = d.as_secs();
    format!("{:02}:{:02}:{}", (total / 3600) % 24, (total / 60) % 60, total % 60)
}

/// `TimeSpan.ToString()` of whole seconds: `hh:mm:ss`, with `d.` in front from a day on.
pub fn format_timestamp(d: Duration) -> String {
    let total = d.as_secs();
    let (days, h, m, s) = (total / 86400, (total / 3600) % 24, (total / 60) % 60, total % 60);
    if days > 0 { format!("{days}.{h:02}:{m:02}:{s:02}") } else { format!("{h:02}:{m:02}:{s:02}") }
}

impl VideoInfo {
    /// `VideoInfo.ToString` with the localized formats (`VideoInfo_Summary`, `VideoInfo_Video_details`,
    /// `VideoInfo_Audio_details`).
    pub fn summary(&self, summary: &str, video: &str, audio: &str) -> String {
        let name = self.file_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut text = summary.replace("{0}", &name).replace("{1}", &format_duration_summary(self.duration)).replace("{2}", &self.bitrate.to_string());
        if !self.video_codec.is_empty() {
            text += &video
                .replace("{0}", &self.video_codec)
                .replace("{1}", &self.width.to_string())
                .replace("{2}", &self.height.to_string())
                .replace("{3}", &format_fps(self.fps));
        }
        if !self.audio_codec.is_empty() {
            text += &audio.replace("{0}", &self.audio_codec);
        }
        text
    }
}

/// Where the thumbnails go (`ThumbnailLocationType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Location {
    #[default]
    DefaultFolder,
    ParentFolder,
    CustomFolder,
}

/// The `VideoThumbnailOptions` the thumbnailer reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub location: Location,
    pub default_folder: PathBuf,
    /// Already expanded (`FileHelpers.ExpandFolderVariables`).
    pub custom_folder: PathBuf,
    /// The image file extension: `png`, `jpg`, `webp`, `gif` or `bmp`.
    pub extension: String,
    pub count: u32,
    pub filename_suffix: String,
    pub random_frame: bool,
    pub keep_screenshots: bool,
    pub max_thumbnail_width: u32,
    pub combine: bool,
    pub padding: u32,
    pub spacing: u32,
    pub columns: u32,
    pub add_video_info: bool,
    pub add_timestamp: bool,
    pub draw_shadow: bool,
    pub draw_border: bool,
}

/// `VideoThumbnailInfo`: a saved image and the time its frame was taken at (none for the contact sheet).
#[derive(Clone, Debug, PartialEq)]
pub struct Thumbnail {
    pub path: PathBuf,
    pub timestamp: Option<Duration>,
}

/// `GetTimeSlice`: whole seconds.
fn time_slice(duration: Duration, count: u32) -> u64 {
    (duration.as_secs_f64() / count.max(1) as f64) as u64
}

/// When each frame is taken, in whole seconds: `slice * (i + 1)`, or with `random` a random time between the
/// `(i + 1)`-th and `(i + 2)`-th of `count + 2` slices (`GetRandomTimeSlice`), `random()` giving a number in `[0, 1)`.
///
/// Two cases differ from legacy: the frame at the very end, where there is none to take, is taken half a slice
/// before it, and a video with less than a second per frame is divided in milliseconds, where legacy takes its first
/// frame every time.
pub fn frame_times(duration: Duration, count: u32, random: bool, mut rng: impl FnMut() -> f64) -> Vec<Duration> {
    if time_slice(duration, if random { count + 2 } else { count }) == 0 {
        let slice = duration.as_secs_f64() / f64::from(count + if random { 2 } else { 1 });
        let ms = |i: u32| (slice * (f64::from(i + 1) + if random { rng() } else { 0.0 }) * 1000.0) as u64;
        return (0..count).map(ms).map(Duration::from_millis).collect();
    }
    (0..count)
        .map(|i| {
            if random {
                let slice = time_slice(duration, count + 2);
                let (a, b) = (slice * u64::from(i + 1), slice * u64::from(i + 2));
                Duration::from_secs((rng() * (b - a) as f64) as u64 + a)
            } else {
                let slice = Duration::from_secs(time_slice(duration, count));
                let t = slice * (i + 1);
                if t < duration { t } else { t - slice / 2 }
            }
        })
        .collect()
}

/// A time in seconds, `12` or `0.25`, as FFmpeg takes it and the file names have it.
fn format_seconds(t: Duration) -> String {
    let text = format!("{}.{:03}", t.as_secs(), t.subsec_millis());
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn output_folder(options: &Options, video: &Path) -> Result<PathBuf> {
    let folder = match options.location {
        Location::DefaultFolder => options.default_folder.clone(),
        Location::ParentFolder => video.parent().map(Path::to_path_buf).unwrap_or_default(),
        Location::CustomFolder => options.custom_folder.clone(),
    };
    std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    Ok(folder)
}

/// A xorshift seeded from the clock, for the random frames (`RandomFast`).
fn clock_rng() -> impl FnMut() -> f64 {
    let mut state = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E37_79B9) | 1;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// `TakeThumbnails`: the frames as files, then the contact sheet when combining. `info_text` is the video's summary
/// line for the sheet. `progress(done, total)` is called after each frame. `None` when FFmpeg finds no video in the file.
pub fn take_thumbnails(
    video: &Path,
    options: &Options,
    info_text: impl Fn(&VideoInfo) -> String,
    mut progress: impl FnMut(u32, u32),
) -> Result<Option<Vec<Thumbnail>>> {
    let opened = read_video(video).and_then(|read| Ok((read, VideoSource::open(video, DecodeOptions::default())?)));
    let ((info, length), mut source) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            log::warn!("no thumbnails of {}: {e:#}", video.display());
            return Ok(None);
        }
    };
    let mut scaler = Scaler::default();
    if length.is_zero() {
        return Ok(None);
    }
    let folder = output_folder(options, video)?;
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut frames = Vec::new();
    for (i, t) in frame_times(length, options.count, options.random_frame, clock_rng()).into_iter().enumerate() {
        let path = folder.join(format!("{stem}-{}.{}", format_seconds(t), options.extension));
        if save_frame(&mut source, &mut scaler, t, &path)? {
            frames.push(Thumbnail { path, timestamp: Some(t) });
        }
        progress(i as u32 + 1, options.count);
    }
    if frames.is_empty() || !options.combine {
        return Ok(Some(frames));
    }
    let info = options.add_video_info.then(|| info_text(&info));
    let sheet = contact_sheet(&frames, info.as_deref(), options)?;
    let path = folder.join(format!("{stem}{}.{}", options.filename_suffix, options.extension));
    crate::image_converter::save_image(&sheet, &path)?;
    if !options.keep_screenshots {
        for f in &frames {
            let _ = std::fs::remove_file(&f.path);
        }
    }
    Ok(Some(vec![Thumbnail { path, timestamp: None }]))
}

/// Arial 12 pt and 10 pt bold, in pixels (`ImageFont` sizes are points).
const INFO_FONT_PX: f32 = 12.0 * 96.0 / 72.0;
const TIMESTAMP_FONT_PX: f32 = 10.0 * 96.0 / 72.0;

fn fill(color: [u8; 4]) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    paint
}

/// `DrawText` with its top at `y`.
fn draw_text(pixmap: &mut tiny_skia::Pixmap, text: &str, size: f32, bold: bool, x: f32, y: f32, color: [u8; 4]) {
    let t = sharex_imaging::effects::skia::text_path(text, "Arial", size, bold, false);
    if let Some(path) = &t.path {
        pixmap.fill_path(path, &fill(color), tiny_skia::FillRule::Winding, tiny_skia::Transform::from_translate(x, y), None);
    }
}

/// `CombineScreenshots`: the frames (scaled down to the maximum width) in rows of `columns`, on WhiteSmoke, with the
/// video's details above them.
pub fn contact_sheet(frames: &[Thumbnail], info: Option<&str>, options: &Options) -> Result<RgbaImage> {
    let mut images = Vec::new();
    for f in frames {
        let mut image = sharex_imaging::load_image(&f.path)?;
        let max = options.max_thumbnail_width;
        if max > 0 && image.width() > max {
            let h = (max as f32 / image.width() as f32 * image.height() as f32) as u32;
            image = sharex_imaging::effects::resize_smooth(&image, max, h.max(1));
        }
        images.push(image);
    }
    let first = images.first().context("no frames")?;
    let (tw, th) = (first.width(), first.height());
    let columns = options.columns.max(1);
    let rows = (images.len() as u32).div_ceil(columns);
    let (padding, spacing) = (options.padding, options.spacing);
    // `MeasureText(info).Height`: one line of the font's line spacing.
    let info_height = info.map_or(0, |t| sharex_imaging::effects::skia::text_path(t, "Arial", INFO_FONT_PX, false, false).height.ceil() as u32);
    let width = padding * 2 + tw * columns + (columns - 1) * spacing;
    let height = padding * 3 + info_height + th * rows + (rows - 1) * spacing;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).context("contact sheet too large")?;
    pixmap.fill(tiny_skia::Color::from_rgba8(245, 245, 245, 255));
    if let Some(text) = info {
        draw_text(&mut pixmap, text, INFO_FONT_PX, false, padding as f32, padding as f32, [0, 0, 0, 255]);
    }
    let mut y = padding * 2 + info_height;
    let mut index = 0;
    'rows: for _ in 0..rows {
        let mut x = padding;
        for _ in 0..columns {
            if options.draw_shadow {
                const SHADOW: u32 = 3;
                if let Some(r) = tiny_skia::Rect::from_xywh((x + SHADOW) as f32, (y + SHADOW) as f32, tw as f32, th as f32) {
                    pixmap.fill_rect(r, &fill([0, 0, 0, 75]), tiny_skia::Transform::identity(), None);
                }
            }
            let frame = &images[index];
            let resized;
            let frame = if frame.dimensions() != (tw, th) {
                resized = sharex_imaging::effects::resize_smooth(frame, tw, th);
                &resized
            } else {
                frame
            };
            pixmap.draw_pixmap(x as i32, y as i32, to_pixmap(frame).as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
            if options.draw_border {
                // `DrawRectangleProper`: a 1px line on the frame's outermost pixels.
                let black = fill([0, 0, 0, 255]);
                for r in [
                    tiny_skia::Rect::from_xywh(x as f32, y as f32, tw as f32, 1.0),
                    tiny_skia::Rect::from_xywh(x as f32, (y + th - 1) as f32, tw as f32, 1.0),
                    tiny_skia::Rect::from_xywh(x as f32, y as f32, 1.0, th as f32),
                    tiny_skia::Rect::from_xywh((x + tw - 1) as f32, y as f32, 1.0, th as f32),
                ]
                .into_iter()
                .flatten()
                {
                    pixmap.fill_rect(r, &black, tiny_skia::Transform::identity(), None);
                }
            }
            if options.add_timestamp && let Some(t) = frames[index].timestamp {
                const OFFSET: f32 = 10.0;
                let text = format_timestamp(t);
                draw_text(&mut pixmap, &text, TIMESTAMP_FONT_PX, true, x as f32 + OFFSET + 1.0, y as f32 + OFFSET + 1.0, [0, 0, 0, 255]);
                draw_text(&mut pixmap, &text, TIMESTAMP_FONT_PX, true, x as f32 + OFFSET, y as f32 + OFFSET, [255, 255, 255, 255]);
            }
            index += 1;
            if index >= images.len() {
                break 'rows;
            }
            x += tw + spacing;
        }
        y += th + spacing;
    }
    Ok(from_pixmap(&pixmap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_matches_video_info_to_string() {
        let info = VideoInfo {
            file_path: "C:/v/clip.mp4".into(),
            duration: Duration::from_millis(83_450),
            bitrate: 2533,
            video_codec: "h264".into(),
            width: 1920,
            height: 1080,
            fps: 29.97,
            audio_codec: "aac".into(),
        };
        let text = info.summary("Filename: {0}, Duration: {1}, Bitrate: {2} kb/s", ", Video codec: {0}, Resolution: {1}x{2}, FPS: {3}", ", Audio codec: {0}");
        assert_eq!(text, "Filename: clip.mp4, Duration: 00:01:23, Bitrate: 2533 kb/s, Video codec: h264, Resolution: 1920x1080, FPS: 29.97, Audio codec: aac");
        assert_eq!(format_duration_summary(Duration::from_secs(65)), "00:01:5");
        assert_eq!(format_timestamp(Duration::from_secs(3725)), "01:02:05");
        assert_eq!(format_timestamp(Duration::from_secs(90_061)), "1.01:01:01");
        assert_eq!(format_fps(30.0), "30");
        assert_eq!(format_fps(23.976), "23.98");
    }

    #[test]
    fn frames_are_spread_over_the_video() {
        let times = |duration: f64, count, random| -> Vec<f64> {
            frame_times(Duration::from_secs_f64(duration), count, random, || 0.5).iter().map(Duration::as_secs_f64).collect()
        };
        assert_eq!(times(90.5, 9, false), [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0]);
        // There is no frame at the end itself.
        assert_eq!(times(90.0, 9, false)[7..], [80.0, 85.0]);
        assert_eq!(times(3.0, 3, false), [1.0, 2.0, 2.5]);
        // Random: within the (i+1)-th of count + 2 slices.
        assert_eq!(times(110.0, 9, true), [15.0, 25.0, 35.0, 45.0, 55.0, 65.0, 75.0, 85.0, 95.0]);
        // Less than a second per frame: still frames of their own, not the first one every time.
        assert_eq!(times(2.0, 3, false), [0.5, 1.0, 1.5]);
        assert_eq!(times(1.0, 3, true), [0.3, 0.5, 0.7]);
    }

    #[test]
    fn times_are_named_in_seconds() {
        for (ms, text) in [(0, "0"), (12_000, "12"), (100_000, "100"), (250, "0.25"), (1_005, "1.005")] {
            assert_eq!(format_seconds(Duration::from_millis(ms)), text);
        }
    }


    fn options() -> Options {
        Options {
            location: Location::DefaultFolder,
            default_folder: PathBuf::new(),
            custom_folder: PathBuf::new(),
            extension: "png".into(),
            count: 4,
            filename_suffix: "_Thumbnail".into(),
            random_frame: false,
            keep_screenshots: false,
            max_thumbnail_width: 100,
            combine: true,
            padding: 10,
            spacing: 10,
            columns: 3,
            add_video_info: false,
            add_timestamp: false,
            draw_shadow: true,
            draw_border: true,
        }
    }

    /// `seconds` at 10 pictures a second, each second a grey of its own: 40 and 20 more every second.
    fn write_video(path: &Path, seconds: i64) {
        use sharex_ffmpeg::{Encoder, Output, Rational, VideoSettings};
        let mut output = Output::create(path, "mp4").unwrap();
        let settings = VideoSettings {
            width: 160,
            height: 90,
            frame_rate: Rational::new(10, 1),
            format: sys::AV_PIX_FMT_YUV420P,
            bit_rate: 0,
            key_interval: 25,
            options: &[("preset", "ultrafast".to_owned()), ("crf", "10".to_owned())],
        };
        let mut encoder = Encoder::video("libx264", &output, &settings).unwrap();
        let stream = output.add(&encoder).unwrap();
        output.begin(&[]).unwrap();
        for n in 0..seconds * 10 {
            let mut frame = Frame::video(sys::AV_PIX_FMT_YUV420P, 160, 90).unwrap();
            frame.plane_mut(0, 90).unwrap().fill(40 + (n / 10) as u8 * 20);
            frame.plane_mut(1, 45).unwrap().fill(128);
            frame.plane_mut(2, 45).unwrap().fill(128);
            frame.set_pts(n);
            encoder.encode(Some(&frame), &mut output, stream).unwrap();
        }
        encoder.encode(None, &mut output, stream).unwrap();
        output.finish().unwrap();
    }

    /// The libraries are there on every system ShareX has a pinned build for; Intel Macs have none.
    fn libraries_available() -> bool {
        let available = load_libraries().is_ok();
        assert!(available || cfg!(all(target_os = "macos", target_arch = "x86_64")));
        available
    }

    #[test]
    fn the_libraries_take_the_frames_of_their_times() {
        if !libraries_available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("video-thumbs-libraries");
        let video = dir.join("çlip 動画.mp4");
        write_video(&video, 6);
        for extension in ["png", "jpg", "webp", "gif", "bmp"] {
            let options = Options { default_folder: dir.join(extension), extension: extension.into(), count: 6, combine: false, ..options() };
            let mut steps = Vec::new();
            let frames = take_thumbnails(&video, &options, |_| unreachable!(), |done, total| steps.push((done, total))).unwrap().unwrap();
            assert_eq!(steps, (1..=6).map(|n| (n, 6)).collect::<Vec<_>>());
            // One at each second, and one half a second before the end.
            let times: Vec<f64> = frames.iter().map(|f| f.timestamp.unwrap().as_secs_f64()).collect();
            assert_eq!(times, [1.0, 2.0, 3.0, 4.0, 5.0, 5.5]);
            assert_eq!(frames[5].path.file_name().unwrap().to_str().unwrap(), format!("çlip 動画-5.5.{extension}"));
            for (f, t) in frames.iter().zip(&times) {
                let image = sharex_imaging::load_image(&f.path).unwrap();
                assert_eq!(image.dimensions(), (160, 90));
                let expected = ((40.0 + t.floor() * 20.0 - 16.0) * 255.0 / 219.0).round() as i32;
                let pixel = image.get_pixel(80, 45).0;
                assert!(pixel[..3].iter().all(|&c| (i32::from(c) - expected).abs() <= 6) && pixel[3] == 255, "{extension} {t}: {pixel:?}, not {expected}");
            }
        }
    }

    #[test]
    fn the_libraries_describe_the_video_on_the_sheet() {
        if !libraries_available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("video-thumbs-sheet");
        let video = dir.join("clip.mp4");
        write_video(&video, 3);
        let options = Options { default_folder: dir.clone(), add_video_info: true, ..options() };
        let described = std::cell::RefCell::new(None);
        let list = take_thumbnails(&video, &options, |i| { described.replace(Some(i.clone())); "clip".into() }, |_, _| {}).unwrap().unwrap();
        assert_eq!(list, [Thumbnail { path: dir.join("clip_Thumbnail.png"), timestamp: None }]);
        let info = described.take().unwrap();
        assert_eq!((info.duration, info.video_codec.as_str(), info.width, info.height, info.fps), (Duration::from_secs(3), "h264", 160, 90, 10.0));
        assert!(info.bitrate > 0 && info.audio_codec.is_empty(), "{info:?}");
        // Only the sheet and the video are left.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn a_file_without_a_picture_gives_no_thumbnails() {
        if !libraries_available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("video-thumbs-none");
        let text = dir.join("text.mp4");
        std::fs::write(&text, "not a video").unwrap();
        for file in [text, dir.join("missing.mp4")] {
            assert_eq!(take_thumbnails(&file, &options(), |_| String::new(), |_, _| {}).unwrap(), None);
        }
    }

    #[test]
    fn frames_are_turned_upright() {
        if !libraries_available() {
            return;
        }
        // Two pixels side by side, red and blue, turned clockwise.
        let mut frame = Frame::video(sys::AV_PIX_FMT_RGBA, 2, 1).unwrap();
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        frame.plane_mut(0, 1).unwrap()[..8].copy_from_slice(&[red, blue].concat());
        for (turns, size, pixels) in [(0, (2, 1), [red, blue]), (1, (1, 2), [red, blue]), (2, (2, 1), [blue, red]), (3, (1, 2), [blue, red])] {
            let image = upright(&frame, &mut Scaler::default(), turns).unwrap();
            assert_eq!((image.dimensions(), image.into_raw()), (size, pixels.concat()), "{turns}");
        }
    }

    #[test]
    fn contact_sheet_lays_frames_out_in_rows() {
        let dir = sharex_test_support::temp_dir("video-thumbs");
        let frames: Vec<Thumbnail> = (0..4)
            .map(|i| {
                let path = dir.join(format!("f{i}.png"));
                RgbaImage::from_pixel(200, 100, image::Rgba([200, 0, 0, 255])).save(&path).unwrap();
                Thumbnail { path, timestamp: Some(Duration::from_secs(i)) }
            })
            .collect();
        let sheet = contact_sheet(&frames, None, &options()).unwrap();
        // 3 columns of 100x50 (scaled to the maximum width), 2 rows.
        assert_eq!(sheet.dimensions(), (10 * 2 + 100 * 3 + 2 * 10, 10 * 3 + 50 * 2 + 10));
        // Background, border, frame and shadow.
        assert_eq!(sheet.get_pixel(2, 2).0, [245, 245, 245, 255]);
        // The first frame's top-left corner is at (padding, padding * 2).
        assert_eq!(sheet.get_pixel(10, 20).0, [0, 0, 0, 255]);
        assert_eq!(sheet.get_pixel(50, 20).0, [0, 0, 0, 255]);
        assert_eq!(sheet.get_pixel(60, 60).0, [200, 0, 0, 255]);
        let shadow = sheet.get_pixel(111, 72).0;
        assert!(shadow[0] < 245 && shadow[0] > 150, "{shadow:?}");
        // The fourth frame starts the second row; the rest of that row is empty.
        assert_eq!(sheet.get_pixel(60, 30 + 50 + 10 + 25).0, [200, 0, 0, 255]);
        assert_eq!(sheet.get_pixel(180, 30 + 50 + 10 + 25).0, [245, 245, 245, 255]);
    }
}
