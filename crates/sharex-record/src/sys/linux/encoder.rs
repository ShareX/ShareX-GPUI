//! What a native Linux recording is written with: [`crate::GifWriter`] for a GIF and [`crate::mp4`] for an MP4. Either
//! writes a temporary file next to the recording, which takes its place once it is whole.

use crate::mp4::{temp_output_path, Mp4Settings, Mp4Writer};
use crate::{AudioMixer, GifWriter, RecorderCallbacks, RecordingClock, RecordingOptions, VideoEncoderInfo};
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Active output encoder sink (either adaptive [`GifWriter`] or hardware/software MP4).
pub enum LinuxEncoderSink {
    Gif {
        writer: GifWriter,
        temp_path: PathBuf,
        final_path: PathBuf,
        info: VideoEncoderInfo,
    },
    Mp4(Box<Mp4Writer>),
}

impl LinuxEncoderSink {
    pub fn open(
        options: &RecordingOptions,
        width: u32,
        height: u32,
        clock: Arc<RecordingClock>,
        mixer: Option<Arc<AudioMixer>>,
    ) -> Result<Self> {
        crate::create_parent_dir(&options.output_path)?;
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
            let settings = Mp4Settings::from_options(options, width, height)?;
            let sound = mixer.filter(|_| options.has_audio()).map(|mixer| (mixer, clock));
            Ok(Self::Mp4(Box::new(Mp4Writer::start(settings, &discover_render_devices(), temp_path, options.output_path.clone(), sound)?)))
        }
    }

    pub fn info(&self) -> VideoEncoderInfo {
        match self {
            Self::Gif { info, .. } => info.clone(),
            Self::Mp4(mp4) => mp4.info(),
        }
    }

    /// Writes one tightly-packed BGRA8888 frame at `relative_ns`.
    /// Returns `Ok(true)` if written, `Ok(false)` if dropped due to backpressure.
    pub fn write_bgra(&mut self, bgra: &[u8], width: u32, relative_ns: i64) -> Result<bool> {
        match self {
            Self::Gif { writer, .. } => {
                writer.try_write_bgra(bgra, (width as usize) * 4, relative_ns)
            }
            Self::Mp4(mp4) => mp4.write_capture_bgra(bgra, relative_ns),
        }
    }

    /// Repeats the last frame up to the end of the recording. A GIF's last frame lasts as long as it must by itself;
    /// explicit MP4 encoders close the trailing gap inside `finish` with at most one tail frame.
    pub fn fill_until(&mut self, bgra: &[u8], duration_ns: i64) -> Result<()> {
        if let Self::Mp4(mp4) = self
            && !mp4.is_explicit()
        {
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
            Self::Mp4(mp4) => mp4.finish_with_duration(duration_ns, aborted.load(Ordering::Acquire)),
        }
    }
}

/// Whether there is a graphics card that VA-API may encode on, without loading its driver. NVIDIA's own can't.
pub(crate) fn has_va_api_device() -> bool {
    let nvidia = format!("0x{:04x}", crate::sys::NVIDIA);
    discover_render_devices().iter().filter_map(|device| device.file_name()).any(|name| {
        let vendor = fs::read_to_string(Path::new("/sys/class/drm").join(name).join("device/vendor"));
        // Not every system on a chip has a PCI vendor.
        vendor.map_or(true, |vendor| !vendor.trim().eq_ignore_ascii_case(&nvidia))
    })
}

/// The render nodes of the graphics cards, which VA-API encoders are opened with.
pub(crate) fn discover_render_devices() -> Vec<PathBuf> {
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
