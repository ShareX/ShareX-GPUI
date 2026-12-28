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
    Mp4(Mp4Writer),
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
            Ok(Self::Mp4(Mp4Writer::start(settings, &discover_render_devices(), temp_path, options.output_path.clone(), sound)?))
        }
    }

    pub fn info(&self) -> VideoEncoderInfo {
        match self {
            Self::Gif { info, .. } => info.clone(),
            Self::Mp4(mp4) => mp4.info(),
        }
    }

    /// Writes one tightly-packed BGRA8888 frame captured directly into the queued encoder buffer when
    /// possible (avoiding an extra full-frame copy on standard MP4 resolutions).
    /// Returns `Ok(Some(true))` if accepted, `Ok(Some(false))` if dropped/backpressured,
    /// or `Ok(None)` if the closure reported no frame was produced.
    pub fn write_capture_with(
        &mut self,
        width: u32,
        height: u32,
        relative_ns: i64,
        scratch: &mut Vec<u8>,
        fill: impl FnOnce(&mut [u8]) -> Result<bool>,
    ) -> Result<Option<bool>> {
        let row_bytes = (width as usize) * 4;
        let tight_len = row_bytes * (height as usize);
        match self {
            Self::Gif { writer, .. } => {
                if scratch.len() < tight_len {
                    scratch.resize(tight_len, 0);
                }
                if !fill(&mut scratch[..tight_len])? {
                    return Ok(None);
                }
                writer
                    .try_write_bgra(&scratch[..tight_len], row_bytes, relative_ns)
                    .map(Some)
            }
            Self::Mp4(mp4) => {
                let mut called = false;
                let mut produced = false;
                let accepted = mp4.write_capture_bgra_with(relative_ns, |plane, stride| {
                    called = true;
                    if stride == row_bytes && plane.len() >= tight_len {
                        produced = fill(&mut plane[..tight_len])?;
                        Ok(produced)
                    } else {
                        if scratch.len() < tight_len {
                            scratch.resize(tight_len, 0);
                        }
                        produced = fill(&mut scratch[..tight_len])?;
                        if !produced {
                            return Ok(false);
                        }
                        for (dst, src) in plane
                            .chunks_exact_mut(stride)
                            .zip(scratch[..tight_len].chunks_exact(row_bytes))
                        {
                            dst[..row_bytes].copy_from_slice(src);
                        }
                        Ok(true)
                    }
                })?;
                if called && !produced {
                    return Ok(None);
                }
                Ok(Some(accepted))
            }
        }
    }

    /// Finalizes the output file, atomically moving it into place on success, or removes temp files on abort.
    /// For MP4 recordings, repeats the last encoded frame inside the encoder thread through `duration_ns`.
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
            Self::Mp4(mp4) => mp4.finish_extending(duration_ns, aborted.load(Ordering::Acquire)),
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
