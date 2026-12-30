//! Video converter (`ShareX.Tools/Tools/VideoConverter`): how each encoder is used, the output path, a conversion with
//! progress that can be stopped, and what the converted file turned out to be. Port of
//! `VideoConverterViewModel.BuildArguments`, `TaskHelpers.RunVideoConversionAsync` and `VideoConversionOutputInfo`, with
//! FFmpeg's libraries instead of its program.

use crate::transcode::{palette, stamp, Job, Look, Pictures, Sound, Temporary, Text, Voice, Written, EVEN};
use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, Encoder, Input, Kind, Output, Rational, Stream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Loads FFmpeg's libraries, which [`convert`] needs.
pub use sharex_ffmpeg::init as load_libraries;

/// `VideoConverterCodec`, in the settings' `ConverterVideoCodecs` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    X264,
    X265,
    H264Nvenc,
    HevcNvenc,
    H264Amf,
    HevcAmf,
    H264Qsv,
    HevcQsv,
    Vp8,
    Vp9,
    Av1,
    Xvid,
    Gif,
    Webp,
    Apng,
}

impl Codec {
    pub const ALL: [Codec; 15] = [
        Codec::X264,
        Codec::X265,
        Codec::H264Nvenc,
        Codec::HevcNvenc,
        Codec::H264Amf,
        Codec::HevcAmf,
        Codec::H264Qsv,
        Codec::HevcQsv,
        Codec::Vp8,
        Codec::Vp9,
        Codec::Av1,
        Codec::Xvid,
        Codec::Gif,
        Codec::Webp,
        Codec::Apng,
    ];

    /// The ones that can be chosen: FFmpeg's libraries don't have every encoder on every system. On macOS there are none
    /// for NVIDIA's, AMD's and Intel's cards, and none for Xvid and WebP.
    pub fn available() -> Vec<Codec> {
        Self::ALL.into_iter().filter(|c| Encoder::exists(c.encoder())).collect()
    }

    /// FFmpeg's name of the encoder.
    fn encoder(self) -> &'static str {
        match self {
            Codec::X264 => "libx264",
            Codec::X265 => "libx265",
            Codec::H264Nvenc => "h264_nvenc",
            Codec::HevcNvenc => "hevc_nvenc",
            Codec::H264Amf => "h264_amf",
            Codec::HevcAmf => "hevc_amf",
            Codec::H264Qsv => "h264_qsv",
            Codec::HevcQsv => "hevc_qsv",
            Codec::Vp8 => "libvpx",
            Codec::Vp9 => "libvpx-vp9",
            Codec::Av1 => "libsvtav1",
            Codec::Xvid => "libxvid",
            Codec::Gif => "gif",
            Codec::Webp => "libwebp",
            Codec::Apng => "apng",
        }
    }

    /// The pixel formats that are asked for, the one every player has first.
    fn formats(self) -> &'static [&'static str] {
        match self {
            Codec::X264 | Codec::Vp8 | Codec::Xvid => &["yuv420p"],
            // Graphics cards have H.264 in 8 bits only.
            Codec::H264Nvenc | Codec::H264Amf | Codec::H264Qsv => &["yuv420p", "nv12"],
            Codec::HevcNvenc | Codec::HevcAmf => &["yuv420p", "nv12", "p010le"],
            Codec::HevcQsv => &["nv12", "p010le"],
            Codec::X265 | Codec::Vp9 => {
                &["yuv420p", "yuv422p", "yuv444p", "yuv420p10le", "yuv422p10le", "yuv444p10le", "yuv420p12le", "yuv422p12le", "yuv444p12le"]
            }
            Codec::Av1 => &["yuv420p", "yuv420p10le"],
            // `paletteuse` makes them.
            Codec::Gif => &[],
            Codec::Webp => &["bgra", "yuv420p", "yuva420p"],
            Codec::Apng => &["rgb24", "rgba"],
        }
    }

    /// The sound that goes with it.
    fn voice(self) -> Option<Voice> {
        match self {
            Codec::Vp8 | Codec::Vp9 if Encoder::exists(Voice::VORBIS.encoder) => Some(Voice::VORBIS),
            Codec::Vp8 | Codec::Vp9 | Codec::Av1 => Some(Voice::OPUS),
            Codec::Xvid => Some(Voice::MP3),
            Codec::Gif | Codec::Webp | Codec::Apng => None,
            _ => Some(Voice::AAC),
        }
    }

    /// FFmpeg's name of the container its [`Self::extension`] stands for.
    fn container(self) -> &'static str {
        match self {
            Codec::Vp8 | Codec::Vp9 => "webm",
            Codec::Av1 => "matroska",
            Codec::Xvid => "avi",
            Codec::Gif => "gif",
            Codec::Webp => "webp",
            Codec::Apng => "apng",
            _ => "mp4",
        }
    }

    /// `VideoConverterViewModel.Codecs`' display names.
    pub fn display_name(self) -> &'static str {
        match self {
            Codec::X264 => "H.264 / x264",
            Codec::X265 => "H.265 / x265",
            Codec::H264Nvenc => "H.264 / NVENC",
            Codec::HevcNvenc => "HEVC / NVENC",
            Codec::H264Amf => "H.264 / AMF",
            Codec::HevcAmf => "HEVC / AMF",
            Codec::H264Qsv => "H.264 / Quick Sync",
            Codec::HevcQsv => "HEVC / Quick Sync",
            Codec::Vp8 => "VP8",
            Codec::Vp9 => "VP9",
            Codec::Av1 => "AV1",
            Codec::Xvid => "MPEG-4 / Xvid",
            Codec::Gif => "GIF",
            Codec::Webp => "WebP",
            Codec::Apng => "APNG",
        }
    }

    /// `GetFileExtension`.
    pub fn extension(self) -> &'static str {
        match self {
            Codec::Vp8 | Codec::Vp9 => "webm",
            Codec::Av1 => "mkv",
            Codec::Xvid => "avi",
            Codec::Gif => "gif",
            Codec::Webp => "webp",
            Codec::Apng => "apng",
            _ => "mp4",
        }
    }

    /// `ShowsQualityControls`: the animation formats have none.
    pub fn has_quality_controls(self) -> bool {
        !matches!(self, Codec::Gif | Codec::Webp | Codec::Apng)
    }

    /// `CanChooseRateControl`: constant quality or a target bitrate; the hardware encoders take a bitrate only.
    pub fn can_choose_rate_control(self) -> bool {
        matches!(self, Codec::X264 | Codec::X265 | Codec::Vp8 | Codec::Vp9 | Codec::Av1 | Codec::Xvid)
    }

    /// `QualityMinimum` and `QualityMaximum`.
    pub fn quality_range(self) -> (i32, i32) {
        match self {
            Codec::Vp8 => (4, 63),
            Codec::Vp9 | Codec::Av1 => (0, 63),
            Codec::Xvid => (1, 31),
            _ => (0, 51),
        }
    }
}

/// What a conversion is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub input: PathBuf,
    pub codec: Codec,
    pub use_bitrate: bool,
    pub quality: i32,
    /// kb/s.
    pub bitrate: i32,
}

/// `OutputFilePath`: the folder and name, with the encoder's extension when the name has none; empty without both.
pub fn output_file_path(folder: &str, name: &str, codec: Codec) -> Option<PathBuf> {
    if folder.trim().is_empty() || name.trim().is_empty() {
        return None;
    }
    // A name ending in a point has none, and what follows the last point of "clip 03.12.2026 21_37-output" is none.
    let is_extension = |e: &str| (1..=10).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()) && e.bytes().any(|b| b.is_ascii_alphabetic());
    let has_extension = Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(is_extension);
    let name = if has_extension { name.to_owned() } else { format!("{}.{}", name.trim_end_matches('.'), codec.extension()) };
    Some(Path::new(folder).join(name))
}

impl Settings {
    /// `BuildArguments`: the bit rate and the encoder's own options.
    fn options(&self) -> (u64, Vec<(&'static str, String)>) {
        let (min, max) = self.codec.quality_range();
        let quality = self.quality.clamp(min, max);
        let wanted = self.bitrate.max(0) as u64 * 1000;
        let by_rate = self.use_bitrate || !self.codec.can_choose_rate_control();
        let all = |own: &[(&'static str, &str)]| own.iter().map(|(k, v)| (*k, (*v).to_owned())).chain([("threads", "auto".to_owned())]).collect::<Vec<_>>();
        let constant = |rate: u64, mut options: Vec<(&'static str, String)>| {
            if by_rate {
                return (wanted, options);
            }
            options.push(("crf", quality.to_string()));
            (rate, options)
        };
        match self.codec {
            Codec::X264 => constant(0, all(&[("preset", "medium")])),
            Codec::X265 => constant(0, all(&[("preset", "medium"), ("x265-params", "log-level=none")])),
            Codec::H264Nvenc => (wanted, all(&[("preset", "p4"), ("tune", "hq"), ("profile", "high")])),
            Codec::HevcNvenc => (wanted, all(&[("preset", "p4"), ("tune", "hq"), ("profile", "main")])),
            Codec::H264Amf | Codec::HevcAmf => (wanted, all(&[("usage", "transcoding"), ("profile", "main"), ("quality", "balanced")])),
            Codec::H264Qsv | Codec::HevcQsv => (wanted, all(&[("preset", "medium")])),
            // Without a limit it takes 256 kb/s for one.
            Codec::Vp8 => constant(100_000_000, all(&[])),
            Codec::Vp9 | Codec::Av1 => constant(0, all(&[])),
            Codec::Xvid if by_rate => (wanted, all(&[])),
            Codec::Xvid => (0, all(&[("flags", "+qscale"), ("global_quality", &(quality * sys::FF_QP2LAMBDA as i32).to_string())])),
            Codec::Gif | Codec::Apng => (0, all(&[])),
            Codec::Webp => (0, all(&[("lossless", "0"), ("preset", "default")])),
        }
    }

    /// What the pictures of a video at `rate` go through before they are encoded.
    fn filters(&self, rate: Option<Rational>) -> String {
        let fps = |r: Rational| format!("fps={}/{}", r.num, r.den);
        match self.codec {
            // AVI has no times, only a rate.
            Codec::Xvid => format!("{},{EVEN}", fps(rate.filter(|r| r.as_f64() <= 120.0 && r.num <= 65_535).unwrap_or(Rational::new(30, 1)))),
            // A GIF counts in hundredths of a second, and browsers play pictures of a single one slowly.
            Codec::Gif if rate.is_some_and(|r| r.as_f64() > 50.0) => fps(Rational::new(50, 1)),
            Codec::Gif | Codec::Webp | Codec::Apng | Codec::Vp8 | Codec::Vp9 => String::new(),
            _ => EVEN.to_owned(),
        }
    }
}

/// `VideoConversionOutputInfo`: the converted file's size, average bitrate (kb/s) and size in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub file_size: u64,
    pub bitrate_kbps: Option<f64>,
    pub resolution: Option<(u32, u32)>,
}

/// `FromFFmpegOutput`: the bitrate FFmpeg reports, else the size over the duration; the size of the pictures.
fn output_info(output: &Path) -> Option<OutputInfo> {
    let file_size = std::fs::metadata(output).ok()?.len();
    let Ok(mut file) = Input::open(output) else { return Some(OutputInfo { file_size, bitrate_kbps: None, resolution: None }) };
    let video = file.best(Kind::Video).cloned();
    let resolution = video.as_ref().map(|s| (s.width, s.height)).filter(|(w, h)| *w > 0 && *h > 0);
    let reported = file.bit_rate().map(|b| b as f64 / 1000.0);
    // An animated WebP doesn't say how long it is.
    let length = file.duration().or_else(|| file.length(video?.index).ok()?);
    let by_size = || length.map(|seconds| file_size as f64 * 8.0 / 1000.0 / seconds);
    Some(OutputInfo { file_size, bitrate_kbps: reported.or_else(by_size).filter(|b| b.is_finite() && *b > 0.0), resolution })
}

/// How a conversion ended (`VideoConversionResult`).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Succeeded(Option<OutputInfo>),
    Stopped,
    /// Why, when there is something to say.
    Failed(Option<String>),
}

/// `RunVideoConversionAsync`: writes the video to `output`, reporting the percentage, until it ends or `stop` is set.
/// `finished` runs as soon as the file is there (the folder opens there). The file appears when it is whole: a conversion
/// that was stopped or failed leaves nothing, and a file that was there stays.
pub fn convert(s: &Settings, output: &Path, stop: &AtomicBool, progress: impl FnMut(f64), finished: impl FnOnce()) -> Result<Outcome> {
    let extension = output.extension().map_or(s.codec.extension().into(), |e| e.to_string_lossy());
    let output = &sharex_files::linked(output);
    let temporary = Temporary::beside(output, "convert", &format!(".{extension}"));
    match write(s, &temporary.0, stop, progress) {
        Ok(Written::Whole) => {}
        Ok(Written::Nothing) => return Ok(Outcome::Failed(None)),
        Ok(Written::Cancelled) => return Ok(Outcome::Stopped),
        Err(e) => return Ok(Outcome::Failed(Some(format!("{e:#}")))),
    }
    sharex_files::replace(&temporary.0, output).with_context(|| format!("{} can't be written", output.display()))?;
    finished();
    Ok(Outcome::Succeeded(output_info(output)))
}

/// The length of the video in seconds. A file that doesn't say is read for it.
fn length(input: &Path, file: &Input, video: &Stream) -> Result<f64> {
    if let Some(length) = file.duration().or(video.duration) {
        return Ok(length);
    }
    Input::open(input)?.length(video.index)?.context("the video has no length")
}

fn write(s: &Settings, path: &Path, stop: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<Written> {
    let mut file = Input::open(&s.input)?;
    let video = file.best(Kind::Video).context("the file has no picture")?.clone();
    let length = length(&s.input, &file, &video)?;
    let mut percent = |at: f64, from: f64, to: f64| progress(from + (at / length).clamp(0.0, 1.0) * (to - from));
    let filters = s.filters(video.frame_rate);

    // Its own colours are found first, so not all of the pictures have to be in memory for them.
    let mut colours = None;
    if s.codec == Codec::Gif {
        file.keep_only(&[video.index]);
        colours = palette(&mut file, &video, &filters, stop, |at| percent(at, 0.0, 50.0))?;
        if colours.is_none() {
            return Ok(if sharex_media::save::is_cancelled(stop) { Written::Cancelled } else { Written::Nothing });
        }
        file = Input::open(&s.input)?;
    }
    let begun = if colours.is_some() { 50.0 } else { 0.0 };

    // An animated PNG is one whatever its name is, and a name can end in anything.
    let made = if s.codec == Codec::Apng { Output::create(path, "apng") } else { Output::create_by_name(path) };
    let mut output = made.or_else(|_| Output::create(path, s.codec.container()))?;
    let voice = s.codec.voice();
    let sound = file.best(Kind::Audio).cloned().zip(voice);
    let text = match output.format() {
        "matroska" if voice.is_some() => Text::of(&file, sys::AV_CODEC_ID_SUBRIP),
        "webm" => Text::of(&file, sys::AV_CODEC_ID_WEBVTT),
        _ => None,
    };
    let kept = [Some(video.index), sound.as_ref().map(|(s, _)| s.index), text.as_ref().map(Text::index)];
    file.keep_only(&kept.into_iter().flatten().collect::<Vec<_>>());
    output.copy_file_tags(&file)?;
    if voice.is_some() {
        output.copy_chapters(&file)?;
    }

    let has = Encoder::pixel_formats(s.codec.encoder())?;
    let formats = s.codec.formats().iter().copied().filter(|f| has.iter().any(|h| h == f)).collect::<Vec<_>>().join("|");
    let (bit_rate, options) = s.options();
    let look = Look { encoder: s.codec.encoder(), bit_rate, options, filters, formats, palette: colours };
    // With sound both begin where the file does, and alone the pictures begin at once.
    let start = if sound.is_some() || text.is_some() { stamp(&file, &video, 0.0) } else { video.start };
    let pictures = Pictures::new(&file, &video, start, None, look)?;
    let mut sounds = Vec::new();
    if let Some((stream, voice)) = &sound {
        sounds.push(Sound::new(&file, stream, stamp(&file, stream, 0.0), length + 1.0, *voice, &output)?);
    }
    let container: &[(&str, &str)] = match s.codec {
        Codec::Webp => &[("loop", "0")],
        Codec::Apng => &[("plays", "0")],
        _ if matches!(output.format(), "mp4" | "mov" | "ipod") => &[("movflags", "+faststart")],
        _ => &[],
    };
    Job { file, pictures, sounds, text, output, container, cancel: stop }.run(|at| percent(at, begun, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(codec: Codec, use_bitrate: bool, input: &str) -> Settings {
        Settings { input: PathBuf::from(input), codec, use_bitrate, quality: 23, bitrate: 3000 }
    }

    fn options(s: &Settings) -> String {
        let (rate, options) = s.options();
        std::iter::once(format!("{}k", rate / 1000)).chain(options.iter().map(|(k, v)| format!("{k}={v}"))).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn options_match_build_arguments() {
        assert_eq!(options(&settings(Codec::X264, false, "in.mov")), "0k preset=medium threads=auto crf=23");
        assert_eq!(options(&settings(Codec::X265, true, "in.mov")), "3000k preset=medium x265-params=log-level=none threads=auto");
        assert_eq!(options(&settings(Codec::Vp9, false, "in.mov")), "0k threads=auto crf=23");
        // VP8's quality starts at 4, Xvid's ends at 31.
        assert_eq!(options(&Settings { quality: 1, ..settings(Codec::Vp8, false, "in.mov") }), "100000k threads=auto crf=4");
        assert_eq!(options(&Settings { quality: 40, ..settings(Codec::Xvid, false, "in.mov") }), "0k flags=+qscale global_quality=3658 threads=auto");
        assert_eq!(options(&settings(Codec::Xvid, true, "in.mov")), "3000k threads=auto");
        // The hardware encoders take a bit rate only.
        assert_eq!(options(&settings(Codec::HevcNvenc, false, "in.mov")), "3000k preset=p4 tune=hq profile=main threads=auto");
    }

    #[test]
    fn an_avi_and_a_gif_have_a_rate_they_can_hold() {
        let filters = |codec, num, den| settings(codec, false, "in.mov").filters(Some(Rational::new(num, den)));
        assert_eq!(filters(Codec::Xvid, 30_000, 1001), format!("fps=30000/1001,{EVEN}"));
        assert_eq!(filters(Codec::Xvid, 1000, 1), format!("fps=30/1,{EVEN}"));
        assert_eq!(filters(Codec::Gif, 60, 1), "fps=50/1");
        assert_eq!(filters(Codec::Gif, 30, 1), "");
    }

    #[test]
    fn output_path_takes_the_encoder_extension() {
        assert_eq!(output_file_path("C:/v", "clip-output", Codec::Vp9), Some(PathBuf::from("C:/v").join("clip-output.webm")));
        assert_eq!(output_file_path("C:/v", "clip.mkv", Codec::Vp9), Some(PathBuf::from("C:/v").join("clip.mkv")));
        assert_eq!(output_file_path("", "clip", Codec::X264), None);
        assert_eq!(output_file_path("C:/v", " ", Codec::X264), None);
        assert_eq!(output_file_path("C:/v", "clip.", Codec::X264), Some(PathBuf::from("C:/v").join("clip.mp4")));
        // Points in the name are no extension (ShareX#9503).
        for name in ["clip 03.12.2026 21_37_13-output", "clip v1.2", "clip 03.12.2026"] {
            assert_eq!(output_file_path("C:/v", name, Codec::X264), Some(PathBuf::from("C:/v").join(format!("{name}.mp4"))));
        }
    }

    #[test]
    fn codec_rules() {
        assert!(!Codec::Gif.has_quality_controls() && Codec::H264Nvenc.has_quality_controls());
        assert!(Codec::Av1.can_choose_rate_control() && !Codec::H264Qsv.can_choose_rate_control());
        assert_eq!(Codec::Vp9.quality_range(), (0, 63));
        assert_eq!(Codec::Apng.extension(), "apng");
    }

    /// The libraries are there on every system ShareX has a pinned build for; Intel Macs have none.
    fn available() -> bool {
        let available = load_libraries().is_ok();
        assert!(available || cfg!(all(target_os = "macos", target_arch = "x86_64")));
        available
    }

    /// 2 s at 25 pictures a second, each half second a grey of its own, with a tone and subtitles.
    fn write_video(path: &Path, size: (u32, u32), sound: bool) {
        use sharex_ffmpeg::{AudioSettings, Frame, Packet, VideoSettings};
        let mut output = Output::create(path, "matroska").unwrap();
        let video = VideoSettings {
            width: size.0,
            height: size.1,
            frame_rate: Rational::new(25, 1),
            format: sys::AV_PIX_FMT_YUV444P,
            bit_rate: 0,
            key_interval: 25,
            options: &[("preset", "ultrafast".to_owned()), ("crf", "10".to_owned())],
        };
        let mut encoder = Encoder::video("libx264", &output, &video).unwrap();
        let to = output.add(&encoder).unwrap();
        let mut tone = sound.then(|| {
            let settings = AudioSettings { bit_rate: 128_000, ..Default::default() };
            sharex_media::sound::SoundWriter::open("aac", sys::AV_SAMPLE_FMT_FLTP, settings, &mut output).unwrap()
        });
        let text = sound.then(|| output.add_text(sys::AV_CODEC_ID_SUBRIP, Rational::new(1, 1000)).unwrap());
        output.begin(&[]).unwrap();
        for n in 0..50usize {
            let mut frame = Frame::video(sys::AV_PIX_FMT_YUV444P, size.0, size.1).unwrap();
            for (plane, value) in [(0, 60 + (n / 13) as u8 * 40), (1, 128), (2, 128)] {
                frame.plane_mut(plane, size.1 as usize).unwrap().fill(value);
            }
            frame.set_pts(n as i64);
            encoder.encode(Some(&frame), &mut output, to).unwrap();
            if let Some(tone) = &mut tone {
                let samples: Vec<f32> = (n * 1920..(n + 1) * 1920).flat_map(|i| [(i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2]).collect();
                tone.write(&samples, &mut output).unwrap();
            }
            if let (10, Some(text)) = (n, text) {
                let mut packet = Packet::new().unwrap();
                packet.hold(b"Hello", 400, 500).unwrap();
                output.copy(&mut packet, text, Rational::new(1, 1000)).unwrap();
            }
        }
        encoder.encode(None, &mut output, to).unwrap();
        if let Some(tone) = &mut tone {
            tone.finish(&mut output).unwrap();
        }
        output.finish().unwrap();
    }

    /// The codecs and the size of a file, and how many pictures it has with the grey of the middle one, 0 to 255.
    fn contents(path: &Path) -> (Vec<String>, (u32, u32), usize, u8) {
        let mut file = Input::open(path).unwrap();
        let codecs = file.streams().iter().map(|s| s.codec.clone()).collect();
        let s = file.best(Kind::Video).unwrap().clone();
        let mut decoder = sharex_ffmpeg::Decoder::open(&file, s.index, Default::default()).unwrap();
        let mut scaler = sharex_ffmpeg::Scaler::default();
        let (mut packet, mut greys, mut more) = (sharex_ffmpeg::Packet::new().unwrap(), Vec::new(), true);
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != s.index {
                continue;
            }
            crate::transcode::decode(&mut decoder, more.then_some(&packet), |f| {
                let rgb = scaler.convert(&f, sys::AV_PIX_FMT_RGBA, 16, 16)?;
                greys.push(rgb.plane(0, 16).unwrap()[8 * rgb.stride(0) as usize + 32]);
                Ok(())
            })
            .unwrap();
        }
        (codecs, (s.width, s.height), greys.len(), greys[greys.len() / 2])
    }

    #[test]
    fn every_encoder_writes_its_file() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("convert-all");
        let input = dir.join("ä b.mkv");
        write_video(&input, (160, 90), true);
        let here = Codec::available();
        let hardware = [Codec::H264Nvenc, Codec::HevcNvenc, Codec::H264Amf, Codec::HevcAmf, Codec::H264Qsv, Codec::HevcQsv];
        for codec in Codec::ALL.into_iter().filter(|c| !hardware.contains(c)) {
            if !here.contains(&codec) {
                assert!(cfg!(target_os = "macos") && matches!(codec, Codec::Xvid | Codec::Webp), "{codec:?}");
                continue;
            }
            for use_bitrate in [false, true].into_iter().filter(|r| !r || codec.can_choose_rate_control()) {
                let output = dir.join(format!("{codec:?}-{use_bitrate}.{}", codec.extension()));
                let (mut last, mut opened) = (0.0, false);
                let s = Settings { input: input.clone(), codec, use_bitrate, quality: 20, bitrate: 800 };
                let done = convert(&s, &output, &AtomicBool::new(false), |p| { assert!(p >= last && p <= 100.0, "{codec:?}: {p} after {last}"); last = p; }, || opened = true).unwrap();
                let Outcome::Succeeded(Some(info)) = done else { panic!("{codec:?}: {done:?}") };
                assert!(opened && last > 80.0, "{codec:?}: {last}");
                assert_eq!((info.resolution, info.file_size), (Some((160, 90)), std::fs::metadata(&output).unwrap().len()), "{codec:?}");
                assert!(info.bitrate_kbps.is_some_and(|b| b > 1.0), "{codec:?}: {info:?}");
                let (codecs, size, count, grey) = contents(&output);
                let vorbis = if cfg!(target_os = "macos") { "opus" } else { "vorbis" };
                let wanted: &[&str] = match codec {
                    Codec::X264 => &["h264", "aac"],
                    Codec::X265 => &["hevc", "aac"],
                    Codec::Vp8 => &["vp8", vorbis, "webvtt"],
                    Codec::Vp9 => &["vp9", vorbis, "webvtt"],
                    Codec::Av1 => &["av1", "opus", "subrip"],
                    Codec::Xvid => &["mpeg4", "mp3"],
                    Codec::Gif => &["gif"],
                    Codec::Apng => &["apng"],
                    _ => &[],
                };
                assert!(wanted.is_empty() || codecs == wanted, "{codec:?}: {codecs:?}");
                assert_eq!((size, count), ((160, 90), 50), "{codec:?}");
                // The limited range's 100 of the second half second, and 140 of the third.
                assert!((90..=155).contains(&grey), "{codec:?}: {grey}");
            }
        }
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".sharex")));
    }

    #[test]
    fn a_gif_with_an_odd_size_becomes_a_video() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("convert-gif");
        let (video, gif) = (dir.join("a.mkv"), dir.join("a.gif"));
        write_video(&video, (161, 91), false);
        let to = |input: &Path, codec, output: &Path| convert(&settings(codec, false, &input.to_string_lossy()), output, &AtomicBool::new(false), |_| {}, || {}).unwrap();
        assert!(matches!(to(&video, Codec::Gif, &gif), Outcome::Succeeded(_)));
        for (codec, size) in [(Codec::X264, (162, 92)), (Codec::X265, (162, 92)), (Codec::Av1, (162, 92)), (Codec::Xvid, (162, 92)), (Codec::Vp8, (161, 91)), (Codec::Vp9, (161, 91)), (Codec::Apng, (161, 91))] {
            if !Codec::available().contains(&codec) {
                continue;
            }
            let output = dir.join(format!("b.{}", codec.extension()));
            assert!(matches!(to(&gif, codec, &output), Outcome::Succeeded(_)), "{codec:?}: {:?}", to(&gif, codec, &output));
            assert_eq!(contents(&output).1, size, "{codec:?}");
        }
    }

    #[test]
    fn a_stopped_or_failed_conversion_leaves_the_file_there_was() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("convert-stop");
        let (input, output, text) = (dir.join("a.mkv"), dir.join("b.mp4"), dir.join("c.mkv"));
        write_video(&input, (160, 90), true);
        std::fs::write(&output, "old").unwrap();
        std::fs::write(&text, "not a video").unwrap();
        for codec in [Codec::X264, Codec::Gif] {
            let stop = AtomicBool::new(false);
            let s = settings(codec, false, &input.to_string_lossy());
            let done = convert(&s, &output, &stop, |p| stop.store(p > 20.0, std::sync::atomic::Ordering::Relaxed), || panic!("it did not finish"));
            assert_eq!(done.unwrap(), Outcome::Stopped, "{codec:?}");
        }
        let failed = convert(&settings(Codec::X264, false, &text.to_string_lossy()), &output, &AtomicBool::new(false), |_| {}, || panic!("it did not finish"));
        assert!(matches!(failed.unwrap(), Outcome::Failed(Some(_))));
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
    }

    #[test]
    fn a_name_can_end_in_anything() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("convert-names");
        let input = dir.join("a.mkv");
        write_video(&input, (160, 90), true);
        for (codec, name, codecs) in [(Codec::X264, "clip.v2", &["h264", "aac"][..]), (Codec::X265, "clip.mkv", &["hevc", "aac", "subrip"][..]), (Codec::Apng, "clip.png", &["apng"][..])] {
            let output = dir.join(name);
            let done = convert(&settings(codec, false, &input.to_string_lossy()), &output, &AtomicBool::new(false), |_| {}, || {}).unwrap();
            assert!(matches!(done, Outcome::Succeeded(_)), "{name}: {done:?}");
            assert_eq!(contents(&output).0, codecs, "{name}");
        }
    }
}
