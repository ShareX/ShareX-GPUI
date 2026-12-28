//! Hardware-accelerated MP4 (`AVAssetWriter` + VideoToolbox H.264 + AAC 48 kHz) writer.

use crate::{AudioMixer, RecordingOptions, VideoEncoderInfo};
use anyhow::{Result, anyhow, bail};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus,
    AVFileTypeMPEG4, AVMediaTypeAudio, AVMediaTypeVideo, AVVideoAverageBitRateKey, AVVideoCodecKey,
    AVVideoCodecTypeH264, AVVideoColorPrimaries_ITU_R_709_2, AVVideoColorPrimariesKey,
    AVVideoColorPropertiesKey, AVVideoCompressionPropertiesKey, AVVideoExpectedSourceFrameRateKey,
    AVVideoHeightKey, AVVideoMaxKeyFrameIntervalKey, AVVideoProfileLevelH264HighAutoLevel,
    AVVideoProfileLevelKey, AVVideoTransferFunction_ITU_R_709_2, AVVideoTransferFunctionKey,
    AVVideoWidthKey, AVVideoYCbCrMatrix_ITU_R_709_2, AVVideoYCbCrMatrixKey,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger,
    kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};
use objc2_core_foundation::{CFArray, CFRetained, CFString};
use objc2_core_media::{
    CMAudioFormatDescription, CMAudioFormatDescriptionCreate,
    CMAudioSampleBufferCreateReadyWithPacketDescriptions, CMBlockBuffer,
    CMSampleBuffer, CMTime,
    kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferPool, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

const H264_CODEC_FOURCC: u32 = 0x6176_6331; // 'avc1' (`kCMVideoCodecType_H264`)
/// How long the file may take to be written out: a recording that isn't finished is lost, and a slow disk has a lot left
/// to write at the end of a long one.
const FINISH_TIMEOUT: Duration = Duration::from_secs(300);

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn VTCopyVideoEncoderList(
        options: *const c_void,
        list_of_video_encoders_out: *mut *const CFArray,
    ) -> i32;
}

/// Probes VideoToolbox for an H.264 encoder and reports whether hardware acceleration is present.
pub fn probe_h264_encoder(require_hardware: bool) -> Result<VideoEncoderInfo> {
    let mut list_ptr: *const CFArray = null();
    let status = unsafe { VTCopyVideoEncoderList(null(), &mut list_ptr) };

    let mut hw_name: Option<String> = None;
    let mut sw_name: Option<String> = None;

    if status == 0
        && let Some(nn) = NonNull::new(list_ptr as *mut CFArray)
    {
        // SAFETY: `VTCopyVideoEncoderList` returns a +1 retained `CFArray` of `CFDictionary`s.
        let cf_arr = unsafe { CFRetained::from_raw(nn) };
        // SAFETY: `CFArray` is toll-free bridged to `NSArray`.
        let ns_arr: &NSArray<NSDictionary<NSString, AnyObject>> =
            unsafe { &*(&*cf_arr as *const CFArray as *const NSArray<NSDictionary<NSString, AnyObject>>) };

        let k_codec = NSString::from_str("CodecType");
        let k_hw = NSString::from_str("IsHardwareAccelerated");
        let k_display = NSString::from_str("DisplayName");
        let k_name = NSString::from_str("EncoderName");

        let count = ns_arr.count();
        for i in 0..count {
            let dict = ns_arr.objectAtIndex(i);
            let Some(codec_obj) = dict.objectForKey(&k_codec) else {
                continue;
            };
            let codec_num: u32 = unsafe { objc2::msg_send![&*codec_obj, unsignedIntValue] };
            if codec_num != H264_CODEC_FOURCC {
                continue;
            }
            let is_hw: bool = dict
                .objectForKey(&k_hw)
                .map(|o| unsafe { objc2::msg_send![&*o, boolValue] })
                .unwrap_or(false);
            let label = dict
                .objectForKey(&k_display)
                .or_else(|| dict.objectForKey(&k_name))
                .map(|o| {
                    let s: Retained<NSString> = unsafe { objc2::msg_send![&*o, description] };
                    s.to_string()
                })
                .unwrap_or_else(|| "Apple VideoToolbox H.264".into());

            if is_hw {
                hw_name = Some(label);
                break;
            } else if sw_name.is_none() {
                sw_name = Some(label);
            }
        }
    }

    if let Some(name) = hw_name {
        return Ok(VideoEncoderInfo {
            name,
            is_hardware_accelerated: true,
            is_gpu_surface_aware: true,
        });
    }

    if require_hardware && status == 0 && sw_name.is_some() {
        bail!(
            "No hardware-accelerated VideoToolbox H.264 encoder is available, and \
             \"Require hardware video encoding\" is enabled."
        );
    }

    Ok(VideoEncoderInfo {
        name: sw_name.unwrap_or_else(|| "Apple VideoToolbox H.264".into()),
        is_hardware_accelerated: status != 0,
        is_gpu_surface_aware: true,
    })
}

/// `AVAssetWriter` wrapper writing H.264 video and optional 48 kHz stereo AAC audio to `.mp4`.
pub struct AvAssetWriterEncoder {
    output_path: PathBuf,
    width: u32,
    height: u32,
    pixel_format: u32,
    writer: Retained<AVAssetWriter>,
    video_input: Retained<AVAssetWriterInput>,
    pixel_adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    audio_input: Option<Retained<AVAssetWriterInput>>,
    pcm_format_desc: Option<CFRetained<CMAudioFormatDescription>>,
    encoder_info: VideoEncoderInfo,
    session_started: bool,
    video_finished: bool,
    finished: bool,
}

// SAFETY: Used strictly on the dedicated recorder thread from creation through finish/drop.
unsafe impl Send for AvAssetWriterEncoder {}

impl AvAssetWriterEncoder {
    pub fn new(
        options: &RecordingOptions,
        width: u32,
        height: u32,
        pixel_format: u32,
    ) -> Result<Self> {
        let encoder_info = probe_h264_encoder(options.require_hardware_encoder)?;

        crate::create_parent_dir(&options.output_path)?;
        // `AVAssetWriter` refuses to overwrite an existing file; remove any empty placeholder.
        if options.output_path.exists() {
            let _ = std::fs::remove_file(&options.output_path);
        }

        let path_str = options
            .output_path
            .to_str()
            .ok_or_else(|| anyhow!("Output path contains non-UTF-8 characters."))?;
        let ns_path = NSString::from_str(path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let file_type = unsafe { AVFileTypeMPEG4 }
            .ok_or_else(|| anyhow!("AVFileTypeMPEG4 constant unavailable."))?;

        let writer = unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&url, file_type) }
            .map_err(|e| anyhow!("Creating AVAssetWriter failed: {}", e.localizedDescription()))?;

        // Build video compression settings dictionary.
        let video_settings = build_video_settings(options, width, height)?;
        let media_video = unsafe { AVMediaTypeVideo }
            .ok_or_else(|| anyhow!("AVMediaTypeVideo constant unavailable."))?;
        let video_input = unsafe {
            AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                media_video,
                Some(&video_settings),
            )
        };
        unsafe { video_input.setExpectsMediaDataInRealTime(true) };

        let adaptor_attrs = build_pixel_buffer_attributes(width, height, pixel_format);
        let pixel_adaptor = unsafe {
            AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &video_input,
                Some(&adaptor_attrs),
            )
        };

        if !unsafe { writer.canAddInput(&video_input) } {
            bail!("AVAssetWriter rejected the H.264 video input configuration.");
        }
        unsafe { writer.addInput(&video_input) };

        // Optional 48 kHz stereo AAC audio input.
        let (audio_input, pcm_format_desc) = if options.has_audio() {
            let audio_settings = build_aac_audio_settings(options.audio_bitrate);
            let media_audio = unsafe { AVMediaTypeAudio }
                .ok_or_else(|| anyhow!("AVMediaTypeAudio constant unavailable."))?;
            let input = unsafe {
                AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                    media_audio,
                    Some(&audio_settings),
                )
            };
            unsafe { input.setExpectsMediaDataInRealTime(true) };
            if !unsafe { writer.canAddInput(&input) } {
                bail!("AVAssetWriter rejected the AAC audio input configuration.");
            }
            unsafe { writer.addInput(&input) };
            let desc = create_pcm_i16_format_description()?;
            (Some(input), Some(desc))
        } else {
            (None, None)
        };

        if !unsafe { writer.startWriting() } {
            let reason = writer_error_string(&writer);
            bail!("AVAssetWriter startWriting failed: {reason}");
        }

        Ok(Self {
            output_path: options.output_path.clone(),
            width,
            height,
            pixel_format,
            writer,
            video_input,
            pixel_adaptor,
            audio_input,
            pcm_format_desc,
            encoder_info,
            session_started: false,
            video_finished: false,
            finished: false,
        })
    }

    pub fn encoder_info(&self) -> VideoEncoderInfo {
        self.encoder_info.clone()
    }

    /// Allocates a `CVPixelBuffer` matching the adaptor's pixel format (from its pool when
    /// available, or freshly allocated via `CVPixelBufferCreate` otherwise).
    pub fn allocate_pixel_buffer(&self) -> Result<CFRetained<CVPixelBuffer>> {
        let mut raw_ptr: *mut CVPixelBuffer = null_mut();
        if let Some(pool) = unsafe { self.pixel_adaptor.pixelBufferPool() } {
            let status = unsafe {
                CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut raw_ptr))
            };
            if status == 0
                && let Some(nn) = NonNull::new(raw_ptr)
            {
                return Ok(unsafe { CFRetained::from_raw(nn) });
            }
        }
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                self.width as usize,
                self.height as usize,
                self.pixel_format,
                None,
                NonNull::from(&mut raw_ptr),
            )
        };
        if status != 0 {
            bail!("CVPixelBufferCreate failed with CVReturn {status}.");
        }
        let nn = NonNull::new(raw_ptr)
            .ok_or_else(|| anyhow!("CVPixelBufferCreate returned null pixel buffer."))?;
        Ok(unsafe { CFRetained::from_raw(nn) })
    }

    /// Appends a `CVPixelBuffer` video frame at `timestamp_ns` on the recording timeline.
    /// Returns `Ok(false)` when the encoder input is temporarily backpressured (frame dropped).
    pub fn write_video_pixel_buffer(
        &mut self,
        pixel_buffer: &CVPixelBuffer,
        timestamp_ns: i64,
    ) -> Result<bool> {
        self.check_writer_status()?;
        let pts = unsafe { CMTime::new(timestamp_ns.max(0), 1_000_000_000) };
        if !self.session_started {
            unsafe { self.writer.startSessionAtSourceTime(pts) };
            self.session_started = true;
        }
        if !unsafe { self.video_input.isReadyForMoreMediaData() } {
            return Ok(false);
        }
        let ok = unsafe {
            self.pixel_adaptor
                .appendPixelBuffer_withPresentationTime(pixel_buffer, pts)
        };
        if !ok {
            let reason = writer_error_string(&self.writer);
            bail!("AVAssetWriter failed to append video frame: {reason}");
        }
        Ok(true)
    }

    /// Attempts to append interleaved 48 kHz stereo signed 16-bit PCM samples starting at `first_frame`.
    /// Returns `Ok(false)` without blocking when the session has not started yet or the AAC input queue is
    /// backpressured, so the caller can retain and retry the chunk.
    pub fn write_audio_pcm_i16(&mut self, samples: &[i16], first_frame: i64) -> Result<bool> {
        if samples.is_empty() {
            return Ok(true);
        }
        let (Some(audio_input), Some(fmt_desc)) = (&self.audio_input, &self.pcm_format_desc) else {
            return Ok(true);
        };
        if !self.session_started {
            return Ok(false);
        }
        self.check_writer_status()?;

        if !unsafe { audio_input.isReadyForMoreMediaData() } {
            return Ok(false);
        }

        let frame_count = samples.len() / AudioMixer::CHANNELS;
        if frame_count == 0 {
            return Ok(true);
        }
        let byte_len = frame_count * AudioMixer::CHANNELS * std::mem::size_of::<i16>();

        let mut block_ptr: *mut CMBlockBuffer = null_mut();
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                null_mut(),
                byte_len,
                None,
                null(),
                0,
                byte_len,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block_ptr),
            )
        };
        if status != 0 {
            bail!("CMBlockBufferCreateWithMemoryBlock failed with OSStatus {status}.");
        }
        let block_buf = unsafe {
            CFRetained::from_raw(
                NonNull::new(block_ptr)
                    .ok_or_else(|| anyhow!("CMBlockBufferCreateWithMemoryBlock returned null."))?,
            )
        };

        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(
                NonNull::new(samples.as_ptr() as *mut c_void).unwrap(),
                &block_buf,
                0,
                byte_len,
            )
        };
        if status != 0 {
            bail!("CMBlockBufferReplaceDataBytes failed with OSStatus {status}.");
        }

        let pts = unsafe { CMTime::new(first_frame.max(0), AudioMixer::SAMPLE_RATE as i32) };
        let mut sbuf_ptr: *mut CMSampleBuffer = null_mut();
        let status = unsafe {
            CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                None,
                &block_buf,
                fmt_desc,
                frame_count as isize,
                pts,
                null(),
                NonNull::from(&mut sbuf_ptr),
            )
        };
        if status != 0 {
            bail!("CMAudioSampleBufferCreateReadyWithPacketDescriptions failed with OSStatus {status}.");
        }
        let sbuf = unsafe {
            CFRetained::from_raw(
                NonNull::new(sbuf_ptr)
                    .ok_or_else(|| anyhow!("CMAudioSampleBufferCreateReady returned null."))?,
            )
        };

        if !unsafe { audio_input.appendSampleBuffer(&sbuf) } {
            let reason = writer_error_string(&self.writer);
            bail!("AVAssetWriter failed to append audio sample buffer: {reason}");
        }
        Ok(true)
    }

    /// Marks the video input finished before the final audio drain so `AVAssetWriter` does not hold
    /// audio backpressured while waiting for further video frames to interleave.
    pub fn mark_video_finished(&mut self) {
        if !self.video_finished && !self.finished {
            self.video_finished = true;
            unsafe { self.video_input.markAsFinished() };
        }
    }

    /// Finalizes the MP4 container and flushes the moov atom cleanly. The video ends at `duration_ns`: without it,
    /// AVFoundation ends it at the last frame's own timestamp, so that frame isn't shown.
    pub fn finish(&mut self, duration_ns: i64) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.mark_video_finished();
        self.finished = true;
        unsafe {
            if let Some(audio_input) = &self.audio_input {
                audio_input.markAsFinished();
            }
            if self.session_started {
                self.writer.endSessionAtSourceTime(CMTime::new(duration_ns.max(0), 1_000_000_000));
            }
        }

        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let tx = Mutex::new(Some(tx));
        let block = RcBlock::new(move || {
            if let Some(sender) = tx.lock().unwrap().take() {
                let _ = sender.send(());
            }
        });
        unsafe { self.writer.finishWritingWithCompletionHandler(&block) };

        rx.recv_timeout(FINISH_TIMEOUT)
            .map_err(|_| anyhow!("Timed out finalizing AVAssetWriter MP4 output."))?;

        let status = unsafe { self.writer.status() };
        if status != AVAssetWriterStatus::Completed {
            let reason = writer_error_string(&self.writer);
            bail!("AVAssetWriter did not complete cleanly (status={}): {reason}", status.0);
        }
        Ok(())
    }

    /// Cancels writing and removes any partial output file.
    pub fn cancel(&mut self) {
        if !self.finished {
            self.finished = true;
            unsafe { self.writer.cancelWriting() };
        }
        let _ = std::fs::remove_file(&self.output_path);
    }

    fn check_writer_status(&self) -> Result<()> {
        let status = unsafe { self.writer.status() };
        if status == AVAssetWriterStatus::Failed || status == AVAssetWriterStatus::Cancelled {
            let reason = writer_error_string(&self.writer);
            bail!("AVAssetWriter entered failed/cancelled state: {reason}");
        }
        Ok(())
    }
}

impl Drop for AvAssetWriterEncoder {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel();
        }
    }
}

fn writer_error_string(writer: &AVAssetWriter) -> String {
    unsafe { writer.error() }
        .map(|e| e.localizedDescription().to_string())
        .unwrap_or_else(|| "unknown AVAssetWriter error".into())
}

fn build_video_settings(
    options: &RecordingOptions,
    width: u32,
    height: u32,
) -> Result<Retained<NSDictionary<NSString, AnyObject>>> {
    let k_codec = unsafe { AVVideoCodecKey }.ok_or_else(|| anyhow!("AVVideoCodecKey missing"))?;
    let v_h264 =
        unsafe { AVVideoCodecTypeH264 }.ok_or_else(|| anyhow!("AVVideoCodecTypeH264 missing"))?;
    let k_width = unsafe { AVVideoWidthKey }.ok_or_else(|| anyhow!("AVVideoWidthKey missing"))?;
    let k_height =
        unsafe { AVVideoHeightKey }.ok_or_else(|| anyhow!("AVVideoHeightKey missing"))?;
    let k_comp = unsafe { AVVideoCompressionPropertiesKey }
        .ok_or_else(|| anyhow!("AVVideoCompressionPropertiesKey missing"))?;
    let k_bitrate = unsafe { AVVideoAverageBitRateKey }
        .ok_or_else(|| anyhow!("AVVideoAverageBitRateKey missing"))?;
    let k_profile = unsafe { AVVideoProfileLevelKey }
        .ok_or_else(|| anyhow!("AVVideoProfileLevelKey missing"))?;
    let v_profile = unsafe { AVVideoProfileLevelH264HighAutoLevel }
        .ok_or_else(|| anyhow!("AVVideoProfileLevelH264HighAutoLevel missing"))?;
    let k_fps = unsafe { AVVideoExpectedSourceFrameRateKey }
        .ok_or_else(|| anyhow!("AVVideoExpectedSourceFrameRateKey missing"))?;
    let k_keyframe = unsafe { AVVideoMaxKeyFrameIntervalKey }
        .ok_or_else(|| anyhow!("AVVideoMaxKeyFrameIntervalKey missing"))?;

    let v_bitrate = number_u32_obj(options.video_bitrate);
    let v_fps = number_u32_obj(options.frames_per_second);
    let v_keyframe = number_u32_obj(options.frames_per_second.saturating_mul(2).max(1));
    let v_profile_obj = retain_nsstring_as_any(v_profile);

    let comp_dict = NSDictionary::from_retained_objects(
        &[k_bitrate, k_profile, k_fps, k_keyframe],
        &[v_bitrate, v_profile_obj, v_fps, v_keyframe],
    );

    let v_codec_obj = retain_nsstring_as_any(v_h264);
    let v_width = number_u32_obj(width);
    let v_height = number_u32_obj(height);
    let v_comp_obj: Retained<AnyObject> = comp_dict.into();

    let mut keys: Vec<&NSString> = vec![k_codec, k_width, k_height, k_comp];
    let mut vals: Vec<Retained<AnyObject>> = vec![v_codec_obj, v_width, v_height, v_comp_obj];

    // Tag Rec.709 SDR color metadata (essential when tone-mapping HDR displays to SDR).
    if let (
        Some(k_color),
        Some(k_prim),
        Some(v_prim),
        Some(k_xfer),
        Some(v_xfer),
        Some(k_mat),
        Some(v_mat),
    ) = unsafe {
        (
            AVVideoColorPropertiesKey,
            AVVideoColorPrimariesKey,
            AVVideoColorPrimaries_ITU_R_709_2,
            AVVideoTransferFunctionKey,
            AVVideoTransferFunction_ITU_R_709_2,
            AVVideoYCbCrMatrixKey,
            AVVideoYCbCrMatrix_ITU_R_709_2,
        )
    } {
        let color_dict = NSDictionary::from_retained_objects(
            &[k_prim, k_xfer, k_mat],
            &[
                retain_nsstring_as_any(v_prim),
                retain_nsstring_as_any(v_xfer),
                retain_nsstring_as_any(v_mat),
            ],
        );
        keys.push(k_color);
        vals.push(color_dict.into());
    }

    Ok(NSDictionary::from_retained_objects(&keys, &vals))
}

fn build_pixel_buffer_attributes(
    width: u32,
    height: u32,
    pixel_format: u32,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: `CFString` is toll-free bridged to `NSString`.
    let k_fmt: &NSString =
        unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const CFString as *const NSString) };
    let k_w: &NSString =
        unsafe { &*(kCVPixelBufferWidthKey as *const CFString as *const NSString) };
    let k_h: &NSString =
        unsafe { &*(kCVPixelBufferHeightKey as *const CFString as *const NSString) };
    NSDictionary::from_retained_objects(
        &[k_fmt, k_w, k_h],
        &[
            number_u32_obj(pixel_format),
            number_u32_obj(width),
            number_u32_obj(height),
        ],
    )
}

fn build_aac_audio_settings(audio_bitrate: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    let k_fmt = NSString::from_str("AVFormatIDKey");
    let k_rate = NSString::from_str("AVSampleRateKey");
    let k_ch = NSString::from_str("AVNumberOfChannelsKey");
    let k_br = NSString::from_str("AVEncoderBitRateKey");

    let v_fmt = number_u32_obj(kAudioFormatMPEG4AAC);
    let v_rate: Retained<AnyObject> =
        NSNumber::numberWithDouble(AudioMixer::SAMPLE_RATE as f64).into();
    let v_ch = number_u32_obj(AudioMixer::CHANNELS as u32);
    let v_br = number_u32_obj(audio_bitrate);

    NSDictionary::from_retained_objects(&[&*k_fmt, &*k_rate, &*k_ch, &*k_br], &[v_fmt, v_rate, v_ch, v_br])
}

fn create_pcm_i16_format_description() -> Result<CFRetained<CMAudioFormatDescription>> {
    let asbd = AudioStreamBasicDescription {
        mSampleRate: AudioMixer::SAMPLE_RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: (AudioMixer::CHANNELS * std::mem::size_of::<i16>()) as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: (AudioMixer::CHANNELS * std::mem::size_of::<i16>()) as u32,
        mChannelsPerFrame: AudioMixer::CHANNELS as u32,
        mBitsPerChannel: 16,
        mReserved: 0,
    };
    let mut desc_ptr: *const CMAudioFormatDescription = null();
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&asbd),
            0,
            null(),
            0,
            null(),
            None,
            NonNull::from(&mut desc_ptr),
        )
    };
    if status != 0 {
        bail!("CMAudioFormatDescriptionCreate failed with OSStatus {status}.");
    }
    let nn = NonNull::new(desc_ptr as *mut CMAudioFormatDescription)
        .ok_or_else(|| anyhow!("CMAudioFormatDescriptionCreate returned null."))?;
    Ok(unsafe { CFRetained::from_raw(nn) })
}

fn number_u32_obj(val: u32) -> Retained<AnyObject> {
    NSNumber::numberWithUnsignedInt(val).into()
}

fn retain_nsstring_as_any(s: &NSString) -> Retained<AnyObject> {
    // SAFETY: `s` is a valid live `NSString` reference; retaining increments its retain count.
    unsafe { Retained::retain(s as *const NSString as *mut AnyObject) }
        .expect("retaining a valid NSString reference cannot return null")
}
