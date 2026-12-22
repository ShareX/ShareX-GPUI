//! Linux native GIF and hardware-first MP4 (H.264 + AAC) encoding pipeline.
//!
//! - GIF frames stream directly into [`crate::GifWriter`] with zero external tools.
//! - MP4 selects the first working encoder along a hardware-first ladder
//!   (`h264_vaapi` -> `h264_nvenc` -> `h264_v4l2m2m` -> `libx264` / `libopenh264`),
//!   enforces even YUV420 dimensions and `faststart`, mixes 48 kHz stereo audio from
//!   [`crate::AudioMixer`], and writes to an atomic sibling temporary file before rename.

use crate::{AudioMixer, GifWriter, RecorderCallbacks, RecordingClock, RecordingOptions, VideoEncoderInfo};
use anyhow::{Context, Result, bail};
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Concrete H.264 video encoder rung selected for Linux MP4 output.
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

    pub fn ffmpeg_codec(&self) -> &'static str {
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

/// Builds the FFmpeg CLI arguments for piping raw BGRA frames (and optional 48 kHz stereo s16le PCM)
/// into a `faststart` H.264/AAC MP4 file.
#[allow(clippy::too_many_arguments)]
pub fn build_mp4_ffmpeg_args(
    encoder: &Mp4EncoderKind,
    width: u32,
    height: u32,
    fps: u32,
    video_bitrate: u32,
    audio_bitrate: u32,
    audio_pipe_fd: Option<i32>,
    output_path: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
    ];

    if let Mp4EncoderKind::Vaapi { render_device } = encoder {
        args.push("-vaapi_device".into());
        args.push(render_device.to_string_lossy().into_owned());
    }

    args.extend([
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        "bgra".into(),
        "-video_size".into(),
        format!("{width}x{height}"),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        "pipe:0".into(),
    ]);

    if let Some(fd) = audio_pipe_fd {
        args.extend([
            "-f".into(),
            "s16le".into(),
            "-ar".into(),
            AudioMixer::SAMPLE_RATE.to_string(),
            "-ac".into(),
            AudioMixer::CHANNELS.to_string(),
            "-i".into(),
            format!("pipe:{fd}"),
        ]);
    }

    match encoder {
        Mp4EncoderKind::Vaapi { .. } => {
            args.extend([
                "-vf".into(),
                "format=nv12,hwupload".into(),
                "-c:v".into(),
                "h264_vaapi".into(),
                "-b:v".into(),
                video_bitrate.to_string(),
                "-maxrate".into(),
                video_bitrate.to_string(),
                "-bufsize".into(),
                video_bitrate.saturating_mul(2).to_string(),
            ]);
        }
        Mp4EncoderKind::Nvenc => {
            args.extend([
                "-c:v".into(),
                "h264_nvenc".into(),
                "-preset".into(),
                "p4".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-b:v".into(),
                video_bitrate.to_string(),
                "-maxrate".into(),
                video_bitrate.to_string(),
                "-bufsize".into(),
                video_bitrate.saturating_mul(2).to_string(),
            ]);
        }
        Mp4EncoderKind::V4l2M2m => {
            args.extend([
                "-c:v".into(),
                "h264_v4l2m2m".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-b:v".into(),
                video_bitrate.to_string(),
            ]);
        }
        Mp4EncoderKind::SoftwareX264 => {
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "veryfast".into(),
                "-tune".into(),
                "zerolatency".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-b:v".into(),
                video_bitrate.to_string(),
                "-maxrate".into(),
                video_bitrate.to_string(),
                "-bufsize".into(),
                video_bitrate.saturating_mul(2).to_string(),
            ]);
        }
        Mp4EncoderKind::SoftwareOpenH264 => {
            args.extend([
                "-c:v".into(),
                "libopenh264".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-b:v".into(),
                video_bitrate.to_string(),
            ]);
        }
    }

    if audio_pipe_fd.is_some() {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            audio_bitrate.to_string(),
            "-ar".into(),
            AudioMixer::SAMPLE_RATE.to_string(),
            "-ac".into(),
            AudioMixer::CHANNELS.to_string(),
            "-shortest".into(),
        ]);
    } else {
        args.push("-an".into());
    }

    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        "-f".into(),
        "mp4".into(),
        output_path.to_string_lossy().into_owned(),
    ]);

    args
}

/// Parses `ffmpeg -hide_banner -encoders` output to detect available H.264/AAC encoders.
pub fn parse_ffmpeg_encoder_names(stdout: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        if flags.len() == 6 && (flags.starts_with('V') || flags.starts_with('A')) {
            names.push(name.to_string());
        }
    }
    names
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

/// Active output encoder sink (either adaptive [`GifWriter`] or hardware/software MP4).
pub enum LinuxEncoderSink {
    Gif {
        writer: GifWriter,
        temp_path: PathBuf,
        final_path: PathBuf,
        info: VideoEncoderInfo,
    },
    Mp4(Box<Mp4EncoderSession>),
}

impl LinuxEncoderSink {
    pub fn open(
        options: &RecordingOptions,
        width: u32,
        height: u32,
        clock: Arc<RecordingClock>,
        mixer: Option<Arc<AudioMixer>>,
    ) -> Result<Self> {
        if let Some(parent) = crate::parent_dir(&options.output_path) {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating output directory {}", parent.display()))?;
        }
        let temp_path = temp_output_path(&options.output_path);

        if options.is_gif() {
            let writer = GifWriter::new(&temp_path, width, height)?;
            Ok(Self::Gif {
                writer,
                temp_path,
                final_path: options.output_path.clone(),
                info: GifWriter::encoder_info(),
            })
        } else {
            let session = Mp4EncoderSession::start(
                options,
                width,
                height,
                temp_path,
                clock,
                mixer,
            )?;
            Ok(Self::Mp4(Box::new(session)))
        }
    }

    pub fn info(&self) -> VideoEncoderInfo {
        match self {
            Self::Gif { info, .. } => info.clone(),
            Self::Mp4(mp4) => mp4.info.clone(),
        }
    }

    /// Writes one tightly-packed BGRA8888 frame at `relative_ns`.
    /// Returns `Ok(true)` if written, `Ok(false)` if dropped due to backpressure.
    pub fn write_bgra(&mut self, bgra: &[u8], width: u32, relative_ns: i64) -> Result<bool> {
        match self {
            Self::Gif { writer, .. } => {
                writer.try_write_bgra(bgra, (width as usize) * 4, relative_ns)
            }
            Self::Mp4(mp4) => mp4.write_bgra(bgra, relative_ns),
        }
    }

    /// Repeats the last frame up to the end of the recording. A GIF's last frame lasts as long as it must by itself.
    pub fn fill_until(&mut self, bgra: &[u8], duration_ns: i64) -> Result<()> {
        if let Self::Mp4(mp4) = self {
            mp4.write_bgra(bgra, duration_ns - 1)?;
        }
        Ok(())
    }

    /// Finalizes the output file, atomically moving it into place on success, or removes temp files on abort.
    pub fn finish(
        self,
        duration_ns: i64,
        callbacks: &RecorderCallbacks,
        aborted: &AtomicBool,
    ) -> Result<()> {
        match self {
            Self::Gif {
                writer,
                temp_path,
                final_path,
                ..
            } => {
                let res = writer.finish(
                    duration_ns,
                    |pct| callbacks.emit_encoding_progress(pct),
                    || aborted.load(Ordering::Acquire),
                );
                if res.is_err() || aborted.load(Ordering::Acquire) {
                    let _ = fs::remove_file(&temp_path);
                    return res.and_then(|_| bail!("Recording aborted."));
                }
                fs::rename(&temp_path, &final_path).with_context(|| {
                    format!(
                        "renaming {} to {}",
                        temp_path.display(),
                        final_path.display()
                    )
                })?;
                Ok(())
            }
            Self::Mp4(mp4) => mp4.finish(aborted.load(Ordering::Acquire)),
        }
    }
}

pub struct Mp4EncoderSession {
    info: VideoEncoderInfo,
    child: Option<Child>,
    video_stdin: Option<ChildStdin>,
    audio_stop: Arc<AtomicBool>,
    audio_thread: Option<JoinHandle<()>>,
    temp_path: PathBuf,
    final_path: PathBuf,
    finished: bool,
    fps: u32,
    /// Frames given to FFmpeg.
    written: u64,
}

/// How many frames a video of `fps` has at `relative_ns`: the first one is there from the start.
fn frames_due(relative_ns: i64, fps: u32) -> u64 {
    (relative_ns.max(0) as u128 * u128::from(fps) / 1_000_000_000) as u64 + 1
}

impl Mp4EncoderSession {
    fn start(
        options: &RecordingOptions,
        width: u32,
        height: u32,
        temp_path: PathBuf,
        clock: Arc<RecordingClock>,
        mixer: Option<Arc<AudioMixer>>,
    ) -> Result<Self> {
        let kind = select_working_mp4_encoder(&options.ffmpeg_path, width, height, options.require_hardware_encoder)?;
        let info = kind.info();

        // Optional audio pipe fd inherited strictly by the spawned ffmpeg child.
        let (audio_read_fd, audio_write_file) = if mixer.is_some() && options.has_audio() {
            let mut fds = [0 as libc::c_int; 2];
            if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
                bail!("Failed to create audio pipe: {}", std::io::Error::last_os_error());
            }
            let write_file = unsafe { File::from_raw_fd(fds[1]) };
            (Some(fds[0]), Some(write_file))
        } else {
            (None, None)
        };

        let args = build_mp4_ffmpeg_args(
            &kind,
            width,
            height,
            options.frames_per_second,
            options.video_bitrate,
            options.audio_bitrate,
            audio_read_fd,
            &temp_path,
        );

        let mut cmd = Command::new(&options.ffmpeg_path);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        if let Some(read_fd) = audio_read_fd {
            // Clear FD_CLOEXEC strictly in the child process right before exec so only this
            // child inherits the audio pipe read end (async-signal-safe fcntl).
            unsafe {
                cmd.pre_exec(move || {
                    if libc::fcntl(read_fd, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }

        let spawn_res = cmd.spawn().with_context(|| {
            format!("spawning ffmpeg with {} encoder", kind.ffmpeg_codec())
        });

        // Close parent copy of read_fd regardless of spawn outcome.
        if let Some(read_fd) = audio_read_fd {
            unsafe {
                libc::close(read_fd);
            }
        }

        let mut child = spawn_res?;
        let video_stdin = child.stdin.take().context("ffmpeg stdin pipe missing")?;

        let audio_stop = Arc::new(AtomicBool::new(false));
        let audio_thread = if let (Some(mixer), Some(mut pipe_writer)) = (mixer, audio_write_file) {
            let stop = Arc::clone(&audio_stop);
            Some(
                thread::Builder::new()
                    .name("sharex-mp4-audio-pump".into())
                    .spawn(move || {
                        const CHUNK_FRAMES: usize = 960; // 20 ms at 48 kHz
                        let mut pcm = vec![0i16; CHUNK_FRAMES * AudioMixer::CHANNELS];
                        let mut bytes = vec![0u8; pcm.len() * 2];
                        let mut read_cursor: i64 = 0;

                        while !stop.load(Ordering::Acquire) {
                            let elapsed_ns = clock.elapsed_ns();
                            let target_frames = AudioMixer::ns_to_frames(elapsed_ns);
                            // Read 100 ms behind: the mixer drops sound that comes after it was read, and PipeWire can
                            // deliver blocks of 2048 frames and more.
                            let safe_frames = target_frames - 4_800;
                            if safe_frames - read_cursor >= CHUNK_FRAMES as i64 {
                                mixer.read(read_cursor, &mut pcm);
                                read_cursor += CHUNK_FRAMES as i64;
                                for (dst, &s) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(pcm.iter()) {
                                    *dst = s.to_le_bytes();
                                }
                                if pipe_writer.write_all(&bytes).is_err() {
                                    break;
                                }
                            } else {
                                thread::sleep(Duration::from_millis(5));
                            }
                        }
                        // Drain remaining buffered audio up to final elapsed timestamp.
                        let final_frames = AudioMixer::ns_to_frames(clock.elapsed_ns());
                        while read_cursor < final_frames {
                            let rem = ((final_frames - read_cursor) as usize).min(CHUNK_FRAMES);
                            let slice_len = rem * AudioMixer::CHANNELS;
                            mixer.read(read_cursor, &mut pcm[..slice_len]);
                            read_cursor += rem as i64;
                            for (dst, &s) in bytes[..slice_len * 2]
                                .as_chunks_mut::<2>()
                                .0
                                .iter_mut()
                                .zip(pcm[..slice_len].iter())
                            {
                                *dst = s.to_le_bytes();
                            }
                            if pipe_writer.write_all(&bytes[..slice_len * 2]).is_err() {
                                break;
                            }
                        }
                        let _ = pipe_writer.flush();
                    })
                    .context("spawning MP4 audio pump thread")?,
            )
        } else {
            None
        };

        Ok(Self {
            info,
            child: Some(child),
            video_stdin: Some(video_stdin),
            audio_stop,
            audio_thread,
            temp_path,
            final_path: options.output_path.clone(),
            finished: false,
            fps: options.frames_per_second.max(1),
            written: 0,
        })
    }

    /// Writes the frame as often as frames are due at `relative_ns`: every raw frame FFmpeg reads lasts exactly one
    /// frame's time, so without the copies a late one makes the video shorter than the sound.
    fn write_bgra(&mut self, bgra: &[u8], relative_ns: i64) -> Result<bool> {
        let Some(stdin) = self.video_stdin.as_mut() else {
            bail!("MP4 encoder stdin is closed.");
        };
        let due = frames_due(relative_ns, self.fps);
        if self.written >= due {
            return Ok(false);
        }
        while self.written < due {
            stdin
                .write_all(bgra)
                .context("writing raw BGRA frame to MP4 encoder")?;
            self.written += 1;
        }
        Ok(true)
    }

    fn finish(mut self, aborted: bool) -> Result<()> {
        self.finished = true;
        self.audio_stop.store(true, Ordering::Release);
        drop(self.video_stdin.take());
        if let Some(handle) = self.audio_thread.take() {
            let _ = handle.join();
        }

        if let Some(mut child) = self.child.take() {
            if aborted {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&self.temp_path);
                bail!("Recording aborted.");
            }
            let output = child.wait_with_output().context("waiting for MP4 encoder")?;
            if !output.status.success() {
                let _ = fs::remove_file(&self.temp_path);
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!(
                    "MP4 encoder ({}) exited with {}: {}",
                    self.info.name,
                    output.status,
                    stderr.trim()
                );
            }
        }

        if aborted {
            let _ = fs::remove_file(&self.temp_path);
            bail!("Recording aborted.");
        }

        fs::rename(&self.temp_path, &self.final_path).with_context(|| {
            format!(
                "renaming {} to {}",
                self.temp_path.display(),
                self.final_path.display()
            )
        })?;
        Ok(())
    }
}

impl Drop for Mp4EncoderSession {
    fn drop(&mut self) {
        self.audio_stop.store(true, Ordering::Release);
        drop(self.video_stdin.take());
        if let Some(handle) = self.audio_thread.take() {
            let _ = handle.join();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if !self.finished {
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

fn discover_render_devices() -> Vec<PathBuf> {
    let mut devices = Vec::new();
    let Ok(entries) = fs::read_dir("/dev/dri") else {
        return devices;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|s| s.starts_with("renderD"))
        {
            devices.push(entry.path());
        }
    }
    devices.sort();
    devices
}

fn select_working_mp4_encoder(
    ffmpeg_path: &Path,
    width: u32,
    height: u32,
    require_hardware: bool,
) -> Result<Mp4EncoderKind> {
    let enc_out = Command::new(ffmpeg_path)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .with_context(|| {
            format!(
                "Native Linux MP4 encoding requires FFmpeg with H.264/AAC encoders, and {} could not be run (GIF recording needs no external tools)",
                ffmpeg_path.display()
            )
        })?;

    if !enc_out.status.success() {
        bail!("Failed to query available H.264 encoders from ffmpeg.");
    }

    let names = parse_ffmpeg_encoder_names(&String::from_utf8_lossy(&enc_out.stdout));
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let render_devices = discover_render_devices();
    let candidates = build_encoder_candidates(&refs, &render_devices, require_hardware);

    let mut failures = Vec::new();
    for candidate in candidates {
        match probe_encoder(ffmpeg_path, &candidate, width, height) {
            Ok(()) => return Ok(candidate),
            Err(reason) => failures.push(format!("{}: {reason}", candidate.info().name)),
        }
    }

    if require_hardware {
        let detail = if failures.is_empty() {
            "no hardware H.264 encoders (h264_vaapi, h264_nvenc, h264_v4l2m2m) or DRM render nodes were found".to_string()
        } else {
            failures.join("; ")
        };
        bail!(
            "No working hardware H.264 encoder is available ({detail}). Disable \"Require hardware video encoder\" to allow software H.264 encoding."
        );
    }

    let detail = if failures.is_empty() {
        "neither hardware (h264_vaapi/h264_nvenc/h264_v4l2m2m) nor software (libx264/libopenh264) H.264 encoders are installed".to_string()
    } else {
        failures.join("; ")
    };
    bail!("No working H.264 encoder is available ({detail}).")
}

fn probe_encoder(ffmpeg_path: &Path, kind: &Mp4EncoderKind, width: u32, height: u32) -> Result<()> {
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    if let Mp4EncoderKind::Vaapi { render_device } = kind {
        args.push("-vaapi_device".into());
        args.push(render_device.to_string_lossy().into_owned());
    }
    args.extend([
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!("color=c=black:s={width}x{height}:r=30:d=0.04"),
        "-frames:v".into(),
        "1".into(),
    ]);
    match kind {
        Mp4EncoderKind::Vaapi { .. } => {
            args.extend([
                "-vf".into(),
                "format=nv12,hwupload".into(),
                "-c:v".into(),
                "h264_vaapi".into(),
            ]);
        }
        Mp4EncoderKind::Nvenc => {
            args.extend(["-c:v".into(), "h264_nvenc".into(), "-pix_fmt".into(), "yuv420p".into()]);
        }
        Mp4EncoderKind::V4l2M2m => {
            args.extend(["-c:v".into(), "h264_v4l2m2m".into(), "-pix_fmt".into(), "yuv420p".into()]);
        }
        Mp4EncoderKind::SoftwareX264 => {
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        Mp4EncoderKind::SoftwareOpenH264 => {
            args.extend(["-c:v".into(), "libopenh264".into(), "-pix_fmt".into(), "yuv420p".into()]);
        }
    }
    args.extend(["-f".into(), "null".into(), "-".into()]);

    let out = Command::new(ffmpeg_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("failed to run ffmpeg probe")?;

    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let first_line = err.lines().next().unwrap_or("probe failed").trim();
        bail!("{first_line}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn mp4_args_include_faststart_even_size_and_optional_audio_pipe() {
        let args_vaapi = build_mp4_ffmpeg_args(
            &Mp4EncoderKind::Vaapi {
                render_device: PathBuf::from("/dev/dri/renderD128"),
            },
            1280,
            720,
            60,
            8_000_000,
            192_000,
            Some(5),
            Path::new("/tmp/out.mp4"),
        );
        assert!(args_vaapi.windows(2).any(|w| w == ["-vaapi_device", "/dev/dri/renderD128"]));
        assert!(args_vaapi.windows(2).any(|w| w == ["-vf", "format=nv12,hwupload"]));
        assert!(args_vaapi.windows(2).any(|w| w == ["-i", "pipe:5"]));
        assert!(args_vaapi.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(args_vaapi.windows(2).any(|w| w == ["-movflags", "+faststart"]));

        let args_sw = build_mp4_ffmpeg_args(
            &Mp4EncoderKind::SoftwareX264,
            640,
            480,
            30,
            4_000_000,
            128_000,
            None,
            Path::new("/tmp/noaudio.mp4"),
        );
        assert!(args_sw.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(args_sw.contains(&"-an".to_string()));
        assert!(args_sw.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    }

    #[test]
    fn parses_ffmpeg_encoders_list() {
        let sample = "\
Encoders:
 V....D libx264              libx264 H.264 / AVC
 V....D h264_vaapi           H.264/AVC (VAAPI)
 A....D aac                  AAC
";
        let names = parse_ffmpeg_encoder_names(sample);
        assert_eq!(names, vec!["libx264", "h264_vaapi", "aac"]);
    }

    #[test]
    fn temp_output_path_stays_in_same_dir_with_same_extension() {
        let p = temp_output_path(Path::new("/var/tmp/clip.mp4"));
        assert_eq!(p.parent(), Some(Path::new("/var/tmp")));
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert_ne!(p, Path::new("/var/tmp/clip.mp4"));
    }
}
