//! The MP4 of a native Linux recording, and of a Windows one without the graphics adapter's help: H.264 and AAC, encoded with FFmpeg's libraries on a thread of its own.
//!
//! The first encoder that works is taken, the graphics card's before those of the processor: `h264_vaapi`, `h264_nvenc`,
//! `h264_v4l2m2m`, `libx264`, `libopenh264`. Nothing here is Linux's own, so the tests run everywhere.

use crate::{AudioMixer, RecordingClock, VideoEncoderInfo};
use anyhow::{Context, Result, anyhow, bail};
use sharex_ffmpeg::{AudioSettings, Encoder, Frame, Output, Rational, Scaler, Upload, VideoSettings, sys};
use sharex_media::sound::SoundWriter;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

/// Concrete H.264 video encoder rung selected for the MP4 output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mp4EncoderKind {
    Vaapi { render_device: PathBuf },
    Nvenc,
    V4l2M2m,
    SoftwareX264,
    SoftwareOpenH264,
}

impl Mp4EncoderKind {
    pub fn is_hardware(&self) -> bool {
        matches!(self, Self::Vaapi { .. } | Self::Nvenc | Self::V4l2M2m)
    }

    pub fn codec(&self) -> &'static str {
        match self {
            Self::Vaapi { .. } => "h264_vaapi",
            Self::Nvenc => "h264_nvenc",
            Self::V4l2M2m => "h264_v4l2m2m",
            Self::SoftwareX264 => "libx264",
            Self::SoftwareOpenH264 => "libopenh264",
        }
    }

    pub fn info(&self) -> VideoEncoderInfo {
        let name = match self {
            Self::Vaapi { render_device } => {
                format!("VA-API H.264 ({})", render_device.display())
            }
            Self::Nvenc => "NVENC H.264".into(),
            Self::V4l2M2m => "V4L2-M2M H.264".into(),
            Self::SoftwareX264 => "Software H.264 (libx264)".into(),
            Self::SoftwareOpenH264 => "Software H.264 (libopenh264)".into(),
        };
        VideoEncoderInfo {
            name,
            is_hardware_accelerated: self.is_hardware(),
            is_gpu_surface_aware: false,
        }
    }
}

/// Ordered candidate encoder ladder built from available hardware/software encoders.
pub fn build_encoder_candidates(
    available_codecs: &[&str],
    render_devices: &[PathBuf],
    require_hardware: bool,
) -> Vec<Mp4EncoderKind> {
    let has = |name: &str| available_codecs.contains(&name);
    let mut list = Vec::new();

    if has("h264_vaapi") {
        for dev in render_devices {
            list.push(Mp4EncoderKind::Vaapi {
                render_device: dev.clone(),
            });
        }
    }
    if has("h264_nvenc") {
        list.push(Mp4EncoderKind::Nvenc);
    }
    if has("h264_v4l2m2m") {
        list.push(Mp4EncoderKind::V4l2M2m);
    }
    if !require_hardware {
        if has("libx264") {
            list.push(Mp4EncoderKind::SoftwareX264);
        }
        if has("libopenh264") {
            list.push(Mp4EncoderKind::SoftwareOpenH264);
        }
    }
    list
}

impl Mp4EncoderKind {
    /// The encoder's own options.
    fn options(&self, bitrate: u32) -> Vec<(&'static str, String)> {
        let mut options = match self {
            Self::Nvenc => vec![("preset", "p4".to_owned())],
            Self::SoftwareX264 => vec![("preset", "veryfast".to_owned()), ("tune", "zerolatency".to_owned())],
            Self::Vaapi { .. } | Self::V4l2M2m | Self::SoftwareOpenH264 => Vec::new(),
        };
        if !matches!(self, Self::V4l2M2m | Self::SoftwareOpenH264) {
            options.extend([("maxrate", bitrate.to_string()), ("bufsize", bitrate.saturating_mul(2).to_string())]);
        }
        options
    }

    /// The pixel format it is given.
    fn format(&self) -> sys::AVPixelFormat {
        if let Self::Vaapi { .. } = self { sys::AV_PIX_FMT_NV12 } else { sys::AV_PIX_FMT_YUV420P }
    }
}

/// Creates a sibling temporary file path preserving the output extension so `fs::rename` is atomic.
pub fn temp_output_path(final_path: &Path) -> PathBuf {
    let dir = final_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = final_path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_else(|| "recording".into());
    let ext = final_path
        .extension()
        .map(|e| e.to_string_lossy())
        .unwrap_or_else(|| "mp4".into());
    dir.join(format!(".{stem}.{}.tmp.{ext}", uuid::Uuid::new_v4().simple()))
}

#[derive(Clone, Debug)]
pub struct Mp4Settings {
    /// Even, as H.264 has the colours of four pixels in one.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate: u32,
    pub audio_bitrate: u32,
    pub require_hardware: bool,
}

/// An open video encoder with what a picture goes through before it.
struct Pictures {
    encoder: Encoder,
    scaler: Scaler,
    upload: Option<Upload>,
    format: sys::AVPixelFormat,
    size: (u32, u32),
    /// Pictures encoded, which is also the time of the next one.
    written: i64,
}

impl Pictures {
    fn open(kind: &Mp4EncoderKind, s: &Mp4Settings, output: &Output) -> Result<Self> {
        let settings = VideoSettings {
            width: s.width,
            height: s.height,
            frame_rate: Rational::new(s.fps as i32, 1),
            format: kind.format(),
            bit_rate: s.video_bitrate.into(),
            key_interval: 0,
            options: &kind.options(s.video_bitrate),
        };
        let mut upload = None;
        let encoder = if let Mp4EncoderKind::Vaapi { render_device } = kind {
            let mut like = Frame::video(kind.format(), s.width, s.height)?;
            like.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
            let card = upload.insert(Upload::vaapi(render_device, &like, settings.frame_rate.inverse())?);
            Encoder::video_uploaded(kind.codec(), output, &settings, card)?
        } else {
            Encoder::video(kind.codec(), output, &settings)?
        };
        Ok(Self { encoder, scaler: Scaler::default(), upload, format: kind.format(), size: (s.width, s.height), written: 0 })
    }

    /// Encodes a BGRA picture `copies` times: each lasts exactly one frame's time, so without the copies a late one makes
    /// the video shorter than the sound.
    fn write(&mut self, bgra: &Frame, copies: u64, output: &mut Output, stream: usize) -> Result<()> {
        let mut picture = self.scaler.convert(bgra, self.format, self.size.0, self.size.1)?;
        if let Some(upload) = &mut self.upload {
            picture = upload.put(&picture)?;
        }
        for _ in 0..copies {
            picture.renew(self.written, None);
            self.encoder.encode(Some(&picture), output, stream)?;
            self.written += 1;
        }
        Ok(())
    }
}

/// A BGRA picture for [`Pictures::write`]. The encoders are told that theirs is BT.709 in the limited range, so it is
/// converted to that.
fn bgra_frame(width: u32, height: u32) -> Result<Frame> {
    let mut frame = Frame::video(sys::AV_PIX_FMT_BGRA, width, height)?;
    frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
    Ok(frame)
}

/// Copies tightly packed BGRA into the frame.
fn fill(frame: &mut Frame, bgra: &[u8]) -> Result<()> {
    let (stride, row, rows) = (frame.stride(0) as usize, frame.width() as usize * 4, frame.height() as usize);
    if bgra.len() < row * rows {
        bail!("the picture is smaller than the video");
    }
    let to = frame.plane_mut(0, rows).context("no room for the picture")?;
    for (to, from) in to.chunks_exact_mut(stride).zip(bgra.chunks_exact(row)) {
        to[..row].copy_from_slice(from);
    }
    Ok(())
}

/// Encodes a picture with everything the recording will use, so an encoder that is there but doesn't work is passed over
/// before the recording starts.
fn try_encoder(kind: &Mp4EncoderKind, s: &Mp4Settings) -> Result<()> {
    let mut output = Output::nowhere()?;
    let mut pictures = Pictures::open(kind, s, &output)?;
    let stream = output.add(&pictures.encoder)?;
    output.begin(&[])?;
    let mut black = bgra_frame(s.width, s.height)?;
    black.plane_mut(0, s.height as usize).context("no room for the picture")?.fill(0);
    pictures.write(&black, 1, &mut output, stream)?;
    pictures.encoder.encode(None, &mut output, stream)?;
    Ok(output.finish()?)
}

fn choose_encoder(s: &Mp4Settings, render_devices: &[PathBuf]) -> Result<Mp4EncoderKind> {
    sharex_ffmpeg::init()?;
    let names = ["h264_vaapi", "h264_nvenc", "h264_v4l2m2m", "libx264", "libopenh264"];
    let available: Vec<&str> = names.into_iter().filter(|name| Encoder::exists(name)).collect();
    let mut failures = Vec::new();
    for kind in build_encoder_candidates(&available, render_devices, s.require_hardware) {
        match try_encoder(&kind, s) {
            Ok(()) => return Ok(kind),
            Err(e) => failures.push(format!("{}: {e:#}", kind.info().name)),
        }
    }
    let detail = if failures.is_empty() { "none was found".to_owned() } else { failures.join("; ") };
    if s.require_hardware {
        bail!("No working hardware H.264 encoder is available ({detail}). Disable \"Require hardware video encoder\" to allow software H.264 encoding.");
    }
    bail!("No working H.264 encoder is available ({detail}).")
}

/// The sound of the recording, read from the mixer as the pictures come.
struct Sound {
    mixer: Arc<AudioMixer>,
    clock: Arc<RecordingClock>,
    writer: SoundWriter,
    /// Samples (of each channel) that were read.
    read: i64,
}

impl Sound {
    /// 20 ms.
    const BLOCK: i64 = 960;
    /// 100 ms: the mixer drops sound that comes after it was read, and PipeWire can deliver blocks of 2048 samples and more.
    const BEHIND: i64 = 4_800;

    /// Encodes what is safe to read by now.
    fn follow(&mut self, output: &mut Output) -> Result<()> {
        let safe = AudioMixer::ns_to_frames(self.clock.elapsed_ns()) - Self::BEHIND;
        while safe - self.read >= Self::BLOCK {
            self.block(Self::BLOCK, output)?;
        }
        Ok(())
    }

    /// Encodes the rest, up to sample `end`.
    fn finish(&mut self, end: i64, output: &mut Output) -> Result<()> {
        while self.read < end {
            self.block((end - self.read).min(Self::BLOCK), output)?;
        }
        self.writer.finish(output)
    }

    fn block(&mut self, length: i64, output: &mut Output) -> Result<()> {
        let mut samples = vec![0.0; length as usize * AudioMixer::CHANNELS];
        self.mixer.read_float(self.read, &mut samples);
        samples.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        self.read += length;
        self.writer.write(&samples, output)
    }
}

/// How many frames a video of `fps` has at `relative_ns`: the first one is there from the start.
fn frames_due(relative_ns: i64, fps: u32) -> u64 {
    (relative_ns.max(0) as u128 * u128::from(fps) / 1_000_000_000) as u64 + 1
}

/// Pictures that wait for the encoder. When it can't keep up, the recording waits for it.
const WAITING: usize = 3;

/// An MP4 being recorded. It takes its place when it is whole; until then there is only a temporary file.
pub struct Mp4Writer {
    info: VideoEncoderInfo,
    size: (u32, u32),
    fps: u32,
    /// Frames given to the encoder.
    written: u64,
    /// Pictures with how often each is shown. The encoder ends the file when this is gone.
    pictures: Option<SyncSender<(Frame, u64)>>,
    /// Pictures the encoder is done with, to be used again.
    spare: Receiver<Frame>,
    aborted: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
    temp_path: PathBuf,
    final_path: PathBuf,
}

impl Mp4Writer {
    /// `sound` is what is heard, with the recording's clock.
    pub fn start(
        s: Mp4Settings,
        render_devices: &[PathBuf],
        temp_path: PathBuf,
        final_path: PathBuf,
        sound: Option<(Arc<AudioMixer>, Arc<RecordingClock>)>,
    ) -> Result<Self> {
        let kind = choose_encoder(&s, render_devices)?;
        Self::start_with(&kind, s, temp_path, final_path, sound)
    }

    fn start_with(
        kind: &Mp4EncoderKind,
        s: Mp4Settings,
        temp_path: PathBuf,
        final_path: PathBuf,
        sound: Option<(Arc<AudioMixer>, Arc<RecordingClock>)>,
    ) -> Result<Self> {
        let mut output = Output::create(&temp_path, "mp4")?;
        // From here on the temporary file goes when this does.
        let (pictures, waiting) = sync_channel::<(Frame, u64)>(WAITING);
        let (done, spare) = channel();
        let aborted = Arc::new(AtomicBool::new(false));
        let mut this = Self {
            info: kind.info(),
            size: (s.width, s.height),
            fps: s.fps.max(1),
            written: 0,
            pictures: Some(pictures),
            spare,
            aborted: Arc::clone(&aborted),
            thread: None,
            temp_path,
            final_path,
        };
        let video = Pictures::open(kind, &s, &output)?;
        let stream = output.add(&video.encoder)?;
        let sound = match sound {
            Some((mixer, clock)) => {
                let settings = AudioSettings { sample_rate: AudioMixer::SAMPLE_RATE, bit_rate: s.audio_bitrate.into(), ..Default::default() };
                let writer = SoundWriter::open("aac", sys::AV_SAMPLE_FMT_FLTP, settings, &mut output)?;
                Some(Sound { mixer, clock, writer, read: 0 })
            }
            None => None,
        };
        output.begin(&[("movflags", "+faststart")])?;
        let fps = this.fps;
        let encode = move || encode(video, stream, sound, output, fps, &waiting, &done, &aborted);
        this.thread = Some(std::thread::Builder::new().name("sharex-mp4-encoder".into()).stack_size(8 << 20).spawn(encode).context("spawning the MP4 encoder thread")?);
        Ok(this)
    }

    pub fn info(&self) -> VideoEncoderInfo {
        self.info.clone()
    }

    /// Shows the tightly packed picture from the frame that is due at `relative_ns`, after those that were missed. False
    /// when that one is already there.
    pub fn write_bgra(&mut self, bgra: &[u8], relative_ns: i64) -> Result<bool> {
        let due = frames_due(relative_ns, self.fps);
        if self.written >= due {
            return Ok(false);
        }
        let mut frame = self.spare.try_recv().or_else(|_| bgra_frame(self.size.0, self.size.1))?;
        fill(&mut frame, bgra)?;
        let sent = self.pictures.as_ref().is_some_and(|p| p.send((frame, due - self.written)).is_ok());
        if !sent {
            // Its thread ended early: say why.
            return Err(self.join().err().unwrap_or_else(|| anyhow!("the MP4 encoder has ended")));
        }
        self.written = due;
        Ok(true)
    }

    /// Ends the file and puts it in its place, or removes it when the recording was `aborted`.
    pub fn finish(mut self, aborted: bool) -> Result<()> {
        self.aborted.store(aborted, Ordering::Release);
        self.join()?;
        if aborted {
            bail!("Recording aborted.");
        }
        fs::rename(&self.temp_path, &self.final_path)
            .with_context(|| format!("renaming {} to {}", self.temp_path.display(), self.final_path.display()))
    }

    fn join(&mut self) -> Result<()> {
        drop(self.pictures.take());
        let Some(thread) = self.thread.take() else { return Ok(()) };
        let ended = thread.join().unwrap_or_else(|_| Err(anyhow!("the encoder's thread panicked")));
        ended.with_context(|| format!("MP4 encoder ({})", self.info.name))
    }
}

impl Drop for Mp4Writer {
    fn drop(&mut self) {
        // After `finish` the thread has ended, and a whole file is in its place.
        self.aborted.store(true, Ordering::Release);
        let _ = self.join();
        let _ = fs::remove_file(&self.temp_path);
    }
}

/// The encoder's thread: takes pictures until there are no more, and the sound along with them.
#[allow(clippy::too_many_arguments)]
fn encode(
    mut video: Pictures,
    stream: usize,
    mut sound: Option<Sound>,
    mut output: Output,
    fps: u32,
    pictures: &Receiver<(Frame, u64)>,
    done: &Sender<Frame>,
    aborted: &AtomicBool,
) -> Result<()> {
    loop {
        match pictures.recv_timeout(Duration::from_millis(10)) {
            Ok((frame, copies)) => {
                video.write(&frame, copies, &mut output, stream)?;
                let _ = done.send(frame);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Some(sound) = &mut sound {
            sound.follow(&mut output)?;
        }
    }
    if aborted.load(Ordering::Acquire) {
        return Ok(());
    }
    video.encoder.encode(None, &mut output, stream)?;
    if let Some(sound) = &mut sound {
        // No longer than the pictures.
        let pictures = video.written * i64::from(AudioMixer::SAMPLE_RATE) / i64::from(fps);
        let heard = AudioMixer::ns_to_frames(sound.clock.elapsed_ns());
        sound.finish(heard.min(pictures), &mut output)?;
    }
    Ok(output.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_ffmpeg::{DecodeOptions, Decoder, Input, Kind, Packet};

    #[test]
    fn late_frames_are_made_up_for() {
        assert_eq!(frames_due(0, 30), 1);
        assert_eq!(frames_due(33_000_000, 30), 1);
        assert_eq!(frames_due(34_000_000, 30), 2);
        assert_eq!(frames_due(60_000_000_000 - 1, 60), 3600);
        assert_eq!(frames_due(-5, 60), 1);
    }

    #[test]
    fn encoder_ladder_orders_hardware_first_and_honors_require_hardware() {
        let codecs = ["libx264", "h264_vaapi", "h264_nvenc", "h264_v4l2m2m", "libopenh264"];
        let renders = vec![PathBuf::from("/dev/dri/renderD128")];

        let hw_only = build_encoder_candidates(&codecs, &renders, true);
        assert_eq!(
            hw_only,
            vec![
                Mp4EncoderKind::Vaapi {
                    render_device: PathBuf::from("/dev/dri/renderD128"),
                },
                Mp4EncoderKind::Nvenc,
                Mp4EncoderKind::V4l2M2m,
            ]
        );
        assert!(hw_only.iter().all(Mp4EncoderKind::is_hardware));

        let with_sw = build_encoder_candidates(&codecs, &renders, false);
        assert_eq!(with_sw.len(), 5);
        assert_eq!(with_sw[3], Mp4EncoderKind::SoftwareX264);
        assert_eq!(with_sw[4], Mp4EncoderKind::SoftwareOpenH264);
    }

    #[test]
    fn encoder_ladder_skips_vaapi_when_no_render_nodes_exist() {
        let codecs = ["h264_vaapi", "libx264"];
        let hw_only = build_encoder_candidates(&codecs, &[], true);
        assert!(hw_only.is_empty());

        let sw = build_encoder_candidates(&codecs, &[], false);
        assert_eq!(sw, vec![Mp4EncoderKind::SoftwareX264]);
    }

    #[test]
    fn temp_output_path_stays_in_same_dir_with_same_extension() {
        let p = temp_output_path(Path::new("/var/tmp/clip.mp4"));
        assert_eq!(p.parent(), Some(Path::new("/var/tmp")));
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert_ne!(p, Path::new("/var/tmp/clip.mp4"));
    }

    #[test]
    fn every_encoder_gets_its_own_options() {
        let options = |kind: &Mp4EncoderKind| kind.options(1000).iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        let vaapi = Mp4EncoderKind::Vaapi { render_device: PathBuf::from("/dev/dri/renderD128") };
        assert_eq!(options(&vaapi), "maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::Nvenc), "preset=p4 maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::V4l2M2m), "");
        assert_eq!(options(&Mp4EncoderKind::SoftwareX264), "preset=veryfast tune=zerolatency maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::SoftwareOpenH264), "");
    }

    /// The libraries are there on every system ShareX has a pinned build for; Intel Macs have none.
    fn available() -> bool {
        let available = sharex_ffmpeg::init().is_ok();
        assert!(available || cfg!(all(target_os = "macos", target_arch = "x86_64")));
        available
    }

    const SIZE: (u32, u32) = (322, 180);

    fn settings() -> Mp4Settings {
        Mp4Settings { width: SIZE.0, height: SIZE.1, fps: 30, video_bitrate: 4_000_000, audio_bitrate: 192_000, require_hardware: false }
    }

    fn plain(bgra: [u8; 4]) -> Vec<u8> {
        bgra.repeat((SIZE.0 * SIZE.1) as usize)
    }

    /// The RGB of the middle of each picture, with its time in seconds.
    fn pictures(path: &Path) -> Vec<(f64, [u8; 3])> {
        let mut file = Input::open(path).unwrap();
        let s = file.best(Kind::Video).unwrap().clone();
        assert_eq!((s.codec.as_str(), s.width, s.height), ("h264", SIZE.0, SIZE.1));
        let mut decoder = Decoder::open(&file, s.index, DecodeOptions::default()).unwrap();
        let (mut scaler, mut packet, mut found, mut more) = (Scaler::default(), Packet::new().unwrap(), Vec::new(), true);
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != s.index {
                continue;
            }
            decoder.send(more.then_some(&packet)).unwrap();
            while let Some(f) = decoder.receive().unwrap() {
                assert_eq!((f.color_space(), f.color_range()), (sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG));
                let rgb = scaler.convert(&f, sys::AV_PIX_FMT_RGBA, SIZE.0, SIZE.1).unwrap();
                let at = 90 * rgb.stride(0) as usize + 160 * 4;
                let p = &rgb.plane(0, SIZE.1 as usize).unwrap()[at..at + 3];
                found.push(((f.timestamp() - s.start) as f64 * s.time_base.as_f64(), [p[0], p[1], p[2]]));
            }
        }
        found
    }

    #[test]
    fn a_recording_shows_each_picture_from_its_time_with_its_colour_and_sound() {
        if !available() {
            return;
        }
        // On a computer with a graphics card its encoder is tried too.
        let kinds = [Mp4EncoderKind::Nvenc, Mp4EncoderKind::SoftwareX264];
        for kind in kinds.into_iter().filter(|kind| *kind == Mp4EncoderKind::SoftwareX264 || try_encoder(kind, &settings()).is_ok()) {
            record(&kind);
        }
    }

    fn record(kind: &Mp4EncoderKind) {
        let dir = sharex_test_support::temp_dir("mp4-recording");
        let path = dir.join("ä b.mp4");
        // 1.5 s that have passed, with a tone all along.
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
        for block in 0..150i64 {
            let samples: Vec<f32> = (0..480).flat_map(|i| [((block * 480 + i) as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2]).collect();
            mixer.write(AudioMixer::SOURCE_SYSTEM, block * 10_000_000, 480, &samples, 1.0, false);
        }
        clock.stop_at(1_500_000_000);
        let mut mp4 = Mp4Writer::start_with(kind, settings(), temp_output_path(&path), path.clone(), Some((mixer, clock))).unwrap();
        assert_eq!(mp4.info(), kind.info());
        // Red, green a third of a second later than its turn, blue and white.
        let colours = [([0, 0, 220, 255], [220, 0, 0]), ([0, 200, 0, 255], [0, 200, 0]), ([210, 0, 0, 255], [0, 0, 210]), ([255; 4], [255; 3])];
        let starts = [0i64, 700, 1000, 1200];
        for ((bgra, _), ms) in colours.iter().zip(starts) {
            assert!(mp4.write_bgra(&plain(*bgra), ms * 1_000_000).unwrap());
            assert!(!mp4.write_bgra(&plain(*bgra), ms * 1_000_000).unwrap(), "that frame is there already");
        }
        mp4.write_bgra(&plain(colours[3].0), 1_500_000_000 - 1).unwrap();
        mp4.finish(false).unwrap();

        let shown = pictures(&path);
        assert_eq!(shown.len(), 45);
        for (n, (time, rgb)) in shown.iter().enumerate() {
            assert!((time - n as f64 / 30.0).abs() < 0.001, "{n}: {time}");
            // A late picture is shown for the frames that were missed before it too.
            let ends = [1, 22, 31, 45];
            let wanted = colours[ends.iter().position(|&end| n < end).unwrap()].1;
            assert!(rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 6), "{n}: {rgb:?}, not {wanted:?}");
        }
        let mut reader = sharex_media::sound::SoundReader::open(&path, 48_000, Some(1)).unwrap();
        let mut heard = Vec::new();
        while reader.read(&mut heard).unwrap() {}
        assert!((heard.len() as f64 / 48_000.0 - 1.5).abs() < 0.05, "{}", heard.len());
        let loud = (heard[4_800..60_000].iter().map(|s| s * s).sum::<f32>() / 55_200.0).sqrt();
        // Both channels in one are as loud as two tones added up.
        assert!((loud - 0.5).abs() < 0.02, "{loud}");
        // The index is at the front, so it plays while it loads.
        let bytes = fs::read(&path).unwrap();
        let at = |name: &[u8]| bytes.windows(4).position(|w| w == name).unwrap();
        assert!(at(b"moov") < at(b"mdat"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn an_aborted_or_dropped_recording_leaves_nothing() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-aborted");
        let path = dir.join("a.mp4");
        for finish in [true, false] {
            let mut mp4 = Mp4Writer::start(settings(), &[], temp_output_path(&path), path.clone(), None).unwrap();
            mp4.write_bgra(&plain([1, 2, 3, 255]), 500_000_000).unwrap();
            if finish {
                assert!(mp4.finish(true).is_err());
            } else {
                drop(mp4);
            }
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{finish}");
        }
    }

    #[test]
    fn a_picture_that_is_too_small_is_an_error() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-small");
        let path = dir.join("a.mp4");
        let mut mp4 = Mp4Writer::start(settings(), &[], temp_output_path(&path), path, None).unwrap();
        assert!(mp4.write_bgra(&[0; 16], 0).is_err());
    }
}
