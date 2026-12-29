//! Media Foundation zero-copy GPU H.264/HEVC + AAC MP4 writer, tracked NV12 texture pool, and the bridge to FFmpeg's encoders and the GIF writer.

use super::devices::{ComGuard, MfGuard, create_attributes, create_device_manager, mf_get_string};
use super::graphics::{GpuVideoProcessor, GraphicsDevice, adapter_vendors, nv12_pool_bind_flags};
use super::layout::{
    EncoderAttempt, EncoderCodec, aac_avg_bytes_per_sec, audio_frame_to_hns, build_encoder_attempts,
    WriterChances, WriterStep, encoder_takes_size, first_that_opens, pack_mf_ratio, writer_steps,
};
use super::camera::CameraOverlay;
use crate::mp4::{Captured, Mp4Settings, Mp4Writer, temp_output_path};
use crate::{AudioMixer, GifWriter, RecordingClock, RecordingOptions, VideoEncoderInfo};
use anyhow::{Context, Result, bail};
use sharex_core::enums::ScreenRecordVideoEncoder;
use sharex_ffmpeg::{D3d11Frames, Frame};
use std::collections::hash_map::{Entry, HashMap};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, ID3D11DeviceContext, ID3D11Texture2D,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, ICodecAPI,
    IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFDXGIDeviceManager,
    IMFMediaType, IMFSample, IMFSinkWriter, IMFSinkWriterEx, IMFTrackedSample, IMFTransform,
    MF_LOW_LATENCY, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SA_D3D11_AWARE, MF_SA_D3D11_BINDFLAGS, MF_SINK_WRITER_D3D_MANAGER,
    MF_SINK_WRITER_DISABLE_THROTTLING, MF_TRANSCODE_CONTAINERTYPE, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFCreateDXGISurfaceBuffer,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFCreateVideoSampleFromSurface, MFMediaType_Audio, MFMediaType_Video,
    MFSampleExtension_Discontinuity, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_ENUM_HARDWARE_URL_Attribute, MFT_FRIENDLY_NAME_Attribute,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFTranscodeContainerType_MPEG4, MFVideoFormat_H264,
    MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    eAVEncCommonRateControlMode_UnconstrainedVBR,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows_core::{GUID, HRESULT, HSTRING, Interface, Ref, implement};

/// `MF_E_INVALIDMEDIATYPE` (`0xC00D36B4`).
const MF_E_INVALIDMEDIATYPE: HRESULT = HRESULT(0xC00D_36B4u32 as i32);

const TEXTURE_POOL_SIZE: usize = 8;

struct PoolQueue {
    available: Mutex<VecDeque<usize>>,
    disposed: AtomicBool,
}

impl PoolQueue {
    fn give_back(&self, index: usize) {
        if !self.disposed.load(Ordering::Acquire) {
            self.available.lock().unwrap().push_back(index);
        }
    }
}

#[implement(IMFAsyncCallback)]
struct SampleReleaseCallback {
    slot_index: usize,
    queue: Arc<PoolQueue>,
}

impl IMFAsyncCallback_Impl for SampleReleaseCallback_Impl {
    fn GetParameters(&self, pdwflags: *mut u32, pdwqueue: *mut u32) -> windows_core::Result<()> {
        unsafe {
            if !pdwflags.is_null() {
                *pdwflags = 0;
            }
            if !pdwqueue.is_null() {
                *pdwqueue = 0;
            }
        }
        Err(windows_core::Error::from(E_NOTIMPL))
    }

    fn Invoke(&self, _pasyncresult: Ref<IMFAsyncResult>) -> windows_core::Result<()> {
        self.queue.give_back(self.slot_index);
        Ok(())
    }
}

struct PoolSlot {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    callback: IMFAsyncCallback,
}

/// Bounded pool of NV12 GPU textures tracked by `IMFTrackedSample` so the encoder never stalls.
pub(crate) struct VideoTexturePool {
    slots: Vec<PoolSlot>,
    queue: Arc<PoolQueue>,
}

impl VideoTexturePool {
    pub(crate) fn new(
        graphics: &GraphicsDevice,
        processor: &GpuVideoProcessor,
        encoder_bind_flags: u32,
    ) -> Result<Self> {
        let queue = Arc::new(PoolQueue {
            available: Mutex::new(VecDeque::with_capacity(TEXTURE_POOL_SIZE)),
            disposed: AtomicBool::new(false),
        });
        let bind_flags = nv12_pool_bind_flags(encoder_bind_flags);
        let mut slots = Vec::with_capacity(TEXTURE_POOL_SIZE);
        for index in 0..TEXTURE_POOL_SIZE {
            let texture = graphics.create_texture(
                processor.output_width,
                processor.output_height,
                DXGI_FORMAT_NV12,
                bind_flags,
            )?;
            let view = processor.create_output_view(&texture)?;
            let callback: IMFAsyncCallback = SampleReleaseCallback {
                slot_index: index,
                queue: Arc::clone(&queue),
            }
            .into();
            slots.push(PoolSlot {
                texture,
                view,
                callback,
            });
            queue.available.lock().unwrap().push_back(index);
        }
        Ok(Self { slots, queue })
    }

    pub(crate) fn try_rent(&self) -> Option<usize> {
        self.queue.available.lock().unwrap().pop_front()
    }

    pub(crate) fn return_slot(&self, index: usize) {
        self.queue.give_back(index);
    }

    pub(crate) fn view(&self, index: usize) -> &ID3D11VideoProcessorOutputView {
        &self.slots[index].view
    }

    pub(crate) fn create_sample(&self, index: usize) -> Result<IMFSample> {
        let slot = &self.slots[index];
        let sample = unsafe { MFCreateVideoSampleFromSurface(None) }
            .context("MFCreateVideoSampleFromSurface failed")?;
        let build = (|| -> Result<IMFSample> {
            let buffer = unsafe {
                MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &slot.texture, 0, false)
            }
            .context("MFCreateDXGISurfaceBuffer failed")?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { slot.texture.GetDesc(&mut desc) };
            let nv12_len = desc
                .Width
                .checked_mul(desc.Height)
                .and_then(|n| n.checked_mul(3))
                .map(|n| n / 2)
                .context("NV12 buffer length overflow")?;
            unsafe { buffer.SetCurrentLength(nv12_len) }?;
            unsafe { sample.AddBuffer(&buffer) }?;
            let tracked: IMFTrackedSample = sample
                .cast()
                .context("querying IMFTrackedSample on video sample")?;
            unsafe { tracked.SetAllocator(&slot.callback, None) }
                .context("IMFTrackedSample::SetAllocator failed")?;
            Ok(sample)
        })();
        if build.is_err() {
            self.return_slot(index);
        }
        build
    }
}

impl Drop for VideoTexturePool {
    fn drop(&mut self) {
        self.queue.disposed.store(true, Ordering::Release);
        self.queue.available.lock().unwrap().clear();
    }
}

/// The format of a chosen Media Foundation encoder.
fn chosen_codec(encoder: ScreenRecordVideoEncoder) -> Option<EncoderCodec> {
    match encoder {
        ScreenRecordVideoEncoder::MediaFoundationH264 => Some(EncoderCodec::H264),
        ScreenRecordVideoEncoder::MediaFoundationH265 => Some(EncoderCodec::Hevc),
        _ => None,
    }
}

/// Whether Windows lists an encoder for the format of `encoder`, on the graphics card or not. Opens none of them.
pub(crate) fn has_media_foundation_encoder(encoder: ScreenRecordVideoEncoder) -> bool {
    let subtype = match chosen_codec(encoder) {
        Some(EncoderCodec::H264) => MFVideoFormat_H264,
        Some(EncoderCodec::Hevc) => MFVideoFormat_HEVC,
        None => return false,
    };
    let listed = || -> Result<bool> {
        let _com = ComGuard::init_mta(true)?;
        let _mf = MfGuard::startup()?;
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
        let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
        let (mut found, mut count) = (std::ptr::null_mut(), 0);
        // SAFETY: Windows gives an array of `count` objects, which are released here, in memory that is freed here.
        unsafe {
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&output), &mut found, &mut count)?;
            if !found.is_null() {
                for i in 0..count as usize {
                    drop(found.add(i).read());
                }
                CoTaskMemFree(Some(found.cast()));
            }
        }
        Ok(count > 0)
    };
    listed().unwrap_or_else(|e| {
        log::warn!("listing Media Foundation's encoders failed: {e:#}");
        false
    })
}

/// Windows chose an encoder that isn't the graphics card's although one was required.
#[derive(Debug)]
struct NoHardwareEncoder(String);

impl std::fmt::Display for NoHardwareEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Windows selected '{}', which does not provide D3D11 hardware video encoding on this GPU.",
            self.0
        )
    }
}

impl std::error::Error for NoHardwareEncoder {}

/// Media Foundation `IMFSinkWriter` H.264/HEVC + 48 kHz stereo AAC MP4 writer.
pub(crate) struct MediaFoundationWriter {
    writer: IMFSinkWriter,
    _device_manager: IMFDXGIDeviceManager,
    video_stream: u32,
    audio_stream: Option<u32>,
    started: bool,
    finalized: bool,
    pub(crate) encoder: VideoEncoderInfo,
    pub(crate) encoder_bind_flags: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) frames_per_second: u32,
    pub(crate) adjustment_note: Option<String>,
}

impl MediaFoundationWriter {
    /// With `require_hardware` Windows' software encoder is an error.
    pub(crate) fn create(
        graphics: &GraphicsDevice,
        options: &RecordingOptions,
        width: u32,
        height: u32,
        require_hardware: bool,
    ) -> Result<Self> {
        let attempts = build_encoder_attempts(
            width,
            height,
            options.frames_per_second,
            options.video_bitrate,
            require_hardware,
            chosen_codec(options.video_encoder),
        );
        let wanted = chosen_codec(options.video_encoder).unwrap_or(EncoderCodec::H264);
        let mut last_err: Option<anyhow::Error> = None;
        let mut no_hardware: Option<anyhow::Error> = None;

        for (index, attempt) in attempts.iter().copied().enumerate() {
            match Self::try_open(graphics, options, attempt, require_hardware) {
                Ok(writer) if !encoder_takes_size(&writer.encoder.name, attempt.width, attempt.height) => {
                    log::debug!("{} does not take {}x{}", writer.encoder.name, attempt.width, attempt.height);
                }
                Ok(mut writer) => {
                    if index > 0
                        || attempt.width != width
                        || attempt.height != height
                        || attempt.frames_per_second != options.frames_per_second
                        || attempt.video_bitrate != options.video_bitrate
                        || attempt.codec != wanted
                        || !attempt.full_media_type
                        || !attempt.enable_hardware_transforms
                    {
                        writer.adjustment_note = Some(format!(
                            "Encoder negotiated {} {}x{} @ {} FPS, {} kbps{}{}",
                            attempt.codec.display_name(),
                            attempt.width,
                            attempt.height,
                            attempt.frames_per_second,
                            attempt.video_bitrate / 1000,
                            if attempt.full_media_type {
                                ""
                            } else {
                                " (minimal media type)"
                            },
                            if attempt.enable_hardware_transforms {
                                ""
                            } else {
                                " (software MFT)"
                            },
                        ));
                    }
                    return Ok(writer);
                }
                // The card's encoder refused this size and Windows took its own: a padded one may be large enough.
                Err(err) if err.is::<NoHardwareEncoder>() => {
                    no_hardware.get_or_insert(err);
                }
                Err(err) => {
                    let is_invalid_mt = err.chain().any(|cause| {
                        cause
                            .downcast_ref::<windows_core::Error>()
                            .is_some_and(|we| we.code() == MF_E_INVALIDMEDIATYPE)
                    });
                    // On HEVC attempts, any negotiation or hardware-encoder mismatch falls through to the next one.
                    if attempt.codec == EncoderCodec::Hevc || is_invalid_mt {
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }

        if let Some(err) = no_hardware {
            return Err(err);
        }
        let detail = last_err
            .map(|e| format!(" Last error: {e:#}"))
            .unwrap_or_default();
        bail!(
            "Windows Media Foundation rejected the video format ({width}x{height} at {} FPS, {} kbps). \
             Update your graphics driver, install the Windows Media Feature Pack if using a Windows N edition, \
             or choose an FFmpeg video encoder.{detail}",
            options.frames_per_second,
            options.video_bitrate / 1000,
        )
    }

    fn try_open(
        graphics: &GraphicsDevice,
        options: &RecordingOptions,
        attempt: EncoderAttempt,
        require_hardware: bool,
    ) -> Result<Self> {
        let device_manager = create_device_manager(&graphics.device)?;
        let attrs = create_attributes(5)?;
        unsafe {
            if attempt.enable_hardware_transforms {
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            }
            if attempt.full_media_type {
                attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            }
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &device_manager)?;
        }

        let url = HSTRING::from(options.output_path.as_os_str());
        let writer = unsafe { MFCreateSinkWriterFromURL(&url, None, &attrs) }
            .context("MFCreateSinkWriterFromURL failed")?;

        let codec_guid = match attempt.codec {
            EncoderCodec::H264 => MFVideoFormat_H264,
            EncoderCodec::Hevc => MFVideoFormat_HEVC,
        };
        let video_out = create_video_type(
            codec_guid,
            attempt.width,
            attempt.height,
            attempt.frames_per_second,
            attempt.full_media_type,
        )?;
        unsafe {
            video_out.SetUINT32(&MF_MT_AVG_BITRATE, attempt.video_bitrate)?;
            if attempt.full_media_type {
                // HEVC Main (1) / H.264 Main (77)
                let profile = if attempt.codec == EncoderCodec::Hevc {
                    1u32
                } else {
                    77u32
                };
                video_out.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
            }
        }
        let video_stream = unsafe { writer.AddStream(&video_out) }?;

        let video_in = create_video_type(
            MFVideoFormat_NV12,
            attempt.width,
            attempt.height,
            attempt.frames_per_second,
            attempt.full_media_type,
        )?;
        unsafe { writer.SetInputMediaType(video_stream, &video_in, None) }?;

        let audio_stream = if options.has_audio() {
            Some(add_aac_audio_stream(
                &writer,
                options.audio_bitrate,
                attempt.full_media_type,
            )?)
        } else {
            None
        };

        let (encoder, encoder_bind_flags) = inspect_video_encoder(&writer, video_stream, attempt.frames_per_second)?;
        if require_hardware
            && (!encoder.is_hardware_accelerated || !encoder.is_gpu_surface_aware)
        {
            return Err(NoHardwareEncoder(encoder.name).into());
        }

        unsafe { writer.BeginWriting() }.context("IMFSinkWriter::BeginWriting failed")?;

        Ok(Self {
            writer,
            _device_manager: device_manager,
            video_stream,
            audio_stream,
            started: true,
            finalized: false,
            encoder,
            encoder_bind_flags,
            width: attempt.width,
            height: attempt.height,
            frames_per_second: attempt.frames_per_second,
            adjustment_note: None,
        })
    }

    pub(crate) fn write_video(
        &self,
        sample: &IMFSample,
        timestamp_hns: i64,
        duration_hns: i64,
        discontinuity: bool,
    ) -> Result<()> {
        unsafe {
            sample.SetSampleTime(timestamp_hns)?;
            sample.SetSampleDuration(duration_hns)?;
            if discontinuity {
                sample.SetUINT32(&MFSampleExtension_Discontinuity, 1)?;
            }
            self.writer.WriteSample(self.video_stream, sample)
        }
        .context("IMFSinkWriter::WriteSample (video) failed")
    }

    pub(crate) fn write_audio(&self, pcm: &[i16], frame_offset: i64) -> Result<()> {
        let Some(audio_stream) = self.audio_stream else {
            return Ok(());
        };
        let byte_len = std::mem::size_of_val(pcm) as u32;
        let sample = unsafe { MFCreateSample() }?;
        let buffer = unsafe { MFCreateMemoryBuffer(byte_len) }?;
        let mut dst: *mut u8 = std::ptr::null_mut();
        unsafe { buffer.Lock(&mut dst, None, None) }?;
        unsafe {
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, dst, byte_len as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(byte_len)?;
            sample.AddBuffer(&buffer)?;
        }
        let sample_time = audio_frame_to_hns(frame_offset);
        let sample_end = audio_frame_to_hns(frame_offset + (pcm.len() as i64) / 2);
        unsafe {
            sample.SetSampleTime(sample_time)?;
            sample.SetSampleDuration(sample_end - sample_time)?;
            self.writer.WriteSample(audio_stream, &sample)
        }
        .context("IMFSinkWriter::WriteSample (audio) failed")
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
        if self.started && !self.finalized {
            unsafe {
                let _ = self.writer.NotifyEndOfSegment(self.video_stream);
                self.writer.Finalize()
            }
            .context("IMFSinkWriter::Finalize failed")?;
            self.finalized = true;
        }
        Ok(())
    }
}

fn create_media_type(major: GUID, subtype: GUID) -> Result<IMFMediaType> {
    let mt = unsafe { MFCreateMediaType() }?;
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &major)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
    }
    Ok(mt)
}

fn create_video_type(
    subtype: GUID,
    width: u32,
    height: u32,
    fps: u32,
    include_color_info: bool,
) -> Result<IMFMediaType> {
    let mt = create_media_type(MFMediaType_Video, subtype)?;
    unsafe {
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_mf_ratio(width, height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_mf_ratio(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_mf_ratio(1, 1))?;
        if include_color_info {
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, 2)?; // BT.709
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, 5)?; // BT.709
            mt.SetUINT32(&MF_MT_YUV_MATRIX, 1)?; // BT.709
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, 2)?; // 16-235
        }
    }
    Ok(mt)
}

fn add_aac_audio_stream(
    writer: &IMFSinkWriter,
    bitrate: u32,
    include_profile_level: bool,
) -> Result<u32> {
    let out_mt = create_media_type(MFMediaType_Audio, MFAudioFormat_AAC)?;
    unsafe {
        out_mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        out_mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        out_mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        out_mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, aac_avg_bytes_per_sec(bitrate))?;
        out_mt.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        if include_profile_level {
            out_mt.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        }
    }
    let stream = unsafe { writer.AddStream(&out_mt) }?;

    let in_mt = create_media_type(MFMediaType_Audio, MFAudioFormat_PCM)?;
    unsafe {
        in_mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        in_mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        in_mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        in_mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        in_mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
        writer.SetInputMediaType(stream, &in_mt, None)?;
    }
    Ok(stream)
}

fn inspect_video_encoder(writer: &IMFSinkWriter, video_stream: u32, frames_per_second: u32) -> Result<(VideoEncoderInfo, u32)> {
    let extended: IMFSinkWriterEx = writer
        .cast()
        .context("querying IMFSinkWriterEx for encoder inspection")?;
    for i in 0..8u32 {
        let mut category = GUID::zeroed();
        let mut transform: Option<IMFTransform> = None;
        if unsafe { extended.GetTransformForStream(video_stream, i, Some(&mut category), &mut transform) }.is_err() {
            break;
        }
        let Some(transform) = transform else {
            continue;
        };
        if category != MFT_CATEGORY_VIDEO_ENCODER {
            continue;
        }
        set_variable_bitrate(&transform);
        configure_low_latency(&transform);
        set_keyframe_interval(&transform, frames_per_second * KEYFRAME_SECONDS);
        let attrs = unsafe { transform.GetAttributes() }
            .context("IMFTransform::GetAttributes failed")?;
        let hardware = mf_get_string(&attrs, &MFT_ENUM_HARDWARE_URL_Attribute)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        let d3d11 = unsafe { attrs.GetUINT32(&MF_SA_D3D11_AWARE) }
            .map(|v| v != 0)
            .unwrap_or(false);
        let name = mf_get_string(&attrs, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_else(|_| {
            if hardware {
                "Windows hardware video encoder".into()
            } else {
                "Windows video encoder".into()
            }
        });
        let bind_flags = unsafe { transform.GetInputStreamAttributes(0) }
            .ok()
            .and_then(|in_attrs| unsafe { in_attrs.GetUINT32(&MF_SA_D3D11_BINDFLAGS) }.ok())
            .unwrap_or(0);
        return Ok((
            VideoEncoderInfo {
                name,
                is_hardware_accelerated: hardware,
                is_gpu_surface_aware: d3d11,
            },
            bind_flags,
        ));
    }
    bail!("Media Foundation did not expose the selected video encoder.")
}

/// The bitrate is what a busy picture may take. AMD's encoder keeps to it whatever is on the screen unless it is told
/// not to, and filled a still one with nothing: 60 MB a minute.
fn set_variable_bitrate(transform: &IMFTransform) {
    let Ok(codec) = transform.cast::<ICodecAPI>() else {
        return;
    };
    let mode = eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32;
    if unsafe { codec.IsSupported(&CODECAPI_AVEncCommonRateControlMode) }.is_ok()
        && let Err(err) = unsafe { codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(mode)) }
    {
        log::debug!("setting a variable bitrate: {err}");
    }
}

/// How often a player finds a whole frame to start from when it seeks.
const KEYFRAME_SECONDS: u32 = 2;

/// Some encoders (AMD's) write one keyframe, the first, unless they are told how often: seeking in the recording then
/// decodes it from the start.
fn set_keyframe_interval(transform: &IMFTransform, frames: u32) {
    let Ok(codec) = transform.cast::<ICodecAPI>() else {
        return;
    };
    if unsafe { codec.IsSupported(&CODECAPI_AVEncMPVGOPSize) }.is_ok()
        && let Err(err) = unsafe { codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(frames)) }
    {
        log::debug!("setting the keyframe interval: {err}");
    }
}

fn configure_low_latency(transform: &IMFTransform) {
    let Ok(codec) = transform.cast::<ICodecAPI>() else {
        return;
    };
    if unsafe { codec.IsSupported(&CODECAPI_AVEncCommonLowLatency) }.is_ok() {
        let val = VARIANT::from(true);
        let _ = unsafe { codec.SetValue(&CODECAPI_AVEncCommonLowLatency, &val) };
    }
    if unsafe { codec.IsSupported(&CODECAPI_AVEncMPVDefaultBPictureCount) }.is_ok() {
        let val = VARIANT::from(0u32);
        let _ = unsafe { codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &val) };
    }
}

/// What writes a recording's file.
pub(crate) enum RecordingWriter {
    MediaFoundation(MediaFoundationWriter),
    /// A GIF, or an MP4 of FFmpeg's.
    Bridge(FrameBridge),
}

/// What to try for `options`, in order.
fn steps_for(graphics: &GraphicsDevice, options: &RecordingOptions, width: u32, height: u32) -> Vec<WriterStep> {
    let chances = WriterChances { vendor: graphics.vendor(), vendors: &adapter_vendors(), has_video: graphics.has_video() };
    writer_steps(options.is_gif(), options.video_encoder, (width, height), chances)
}

/// The options that make a writer do what `step` says.
fn options_for(options: &RecordingOptions, step: WriterStep) -> RecordingOptions {
    let mut options = options.clone();
    if let WriterStep::FFmpeg(encoder) = step {
        options.video_encoder = encoder;
    }
    options
}

/// Opens the first writer that works for `options`.
pub(crate) fn open_writer(
    graphics: &GraphicsDevice,
    options: &RecordingOptions,
    width: u32,
    height: u32,
    clock: &Arc<RecordingClock>,
    mixer: &Arc<AudioMixer>,
) -> Result<RecordingWriter> {
    first_that_opens(&steps_for(graphics, options, width, height), |step| {
        let options = options_for(options, step);
        Ok(match step {
            WriterStep::MediaFoundation { require_hardware } => {
                let writer = MediaFoundationWriter::create(graphics, &options, width, height, require_hardware)?;
                if !writer.encoder.is_hardware_accelerated {
                    log::warn!("no graphics card's encoder records this: the processor encodes it with {}", writer.encoder.name);
                }
                RecordingWriter::MediaFoundation(writer)
            }
            _ => RecordingWriter::Bridge(FrameBridge::new(graphics, &options, width, height, Arc::clone(clock), Arc::clone(mixer))?),
        })
    })
}

/// Writes what isn't Media Foundation's: a GIF, or an MP4 with an encoder of FFmpeg's.
enum FrameWriter {
    Gif(GifWriter),
    Mp4(Mp4Writer),
}

/// The way of the pictures to a [`FrameWriter`].
enum FramePath {
    /// Copied to main memory, for writers that run on the processor and encoders of another graphics card.
    Staged(Staged),
    /// Converted on the graphics card that captures them, whose encoder takes them from there.
    OnCard(CardFrames),
}

/// Copies pictures to main memory. Each is read when the next one comes, so that nothing waits for the graphics card.
struct Staged {
    context: ID3D11DeviceContext,
    /// What the processor reads.
    texture: ID3D11Texture2D,
    /// Where the graphics card converts a picture first, and its view. BGRA is copied without it.
    nv12: Option<(ID3D11Texture2D, Option<ID3D11VideoProcessorOutputView>)>,
    height: u32,
    /// The time of the picture in `texture` that wasn't read yet.
    waiting: Option<i64>,
}

impl Staged {
    fn bgra(graphics: &GraphicsDevice, width: u32, height: u32) -> Result<Self> {
        let texture = graphics.create_staging(width, height, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        Ok(Self { context: graphics.context.clone(), texture, nv12: None, height, waiting: None })
    }

    /// Converted to the encoders' format by the graphics card, which is also less to copy. An error when it can't.
    fn nv12(graphics: &GraphicsDevice, width: u32, height: u32, fps: u32) -> Result<Self> {
        let converted = graphics.create_texture(width, height, DXGI_FORMAT_NV12, nv12_pool_bind_flags(0))?;
        // The recording's own processor is made later, as this one is.
        let mut processor = GpuVideoProcessor::new(graphics, width, height, fps, true, width, height)?;
        let view = processor.create_output_view(&converted)?;
        processor.convert(&view, 0, None)?;
        let texture = graphics.create_staging(width, height, DXGI_FORMAT_NV12)?;
        Ok(Self { context: graphics.context.clone(), texture, nv12: Some((converted, None)), height, waiting: None })
    }

    /// Starts to copy the picture `processor` holds, which is shown at `at`.
    fn copy(&mut self, processor: &mut GpuVideoProcessor, frame_number: u32, camera: Option<&CameraOverlay>, at: i64) -> Result<()> {
        self.waiting = None;
        let source = match &mut self.nv12 {
            Some((converted, view)) => {
                let view = match view {
                    Some(view) => view,
                    None => view.insert(processor.create_output_view(converted)?),
                };
                processor.convert(view, frame_number, camera)?;
                converted.clone()
            }
            None => processor.get_bgra_frame(camera)?,
        };
        unsafe {
            self.context.CopyResource(&self.texture, &source);
            self.context.Flush();
        }
        self.waiting = Some(at);
        Ok(())
    }

    /// Gives the picture that waits to `write`. False when that doesn't take it, and it goes on waiting.
    fn deliver(&mut self, write: impl FnOnce(Captured, i64) -> Result<bool>) -> Result<bool> {
        let Some(at) = self.waiting else { return Ok(true) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { self.context.Map(&self.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.context("mapping the staging texture")?;
        let stride = mapped.RowPitch as usize;
        let rows = self.height as usize * if self.nv12.is_some() { 3 } else { 2 } / 2;
        // SAFETY: the texture is mapped with that many rows until it is unmapped below.
        let data = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, stride * rows) };
        let written = write(Captured { data, stride, is_nv12: self.nv12.is_some() }, at);
        unsafe { self.context.Unmap(&self.texture, 0) };
        if matches!(written, Ok(true)) {
            self.waiting = None;
        }
        written
    }
}

/// Writes a picture from main memory. With `wait` only one that is already there is not taken.
fn write_captured(writer: &mut FrameWriter, picture: Captured, at: i64, wait: bool) -> Result<bool> {
    match writer {
        FrameWriter::Gif(gif) => loop {
            let taken = gif.try_write_bgra(picture.data, picture.stride, at)?;
            if taken || !wait {
                return Ok(taken);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        },
        FrameWriter::Mp4(mp4) => mp4.write_capture(picture, at, wait),
    }
}

/// Pictures for an encoder of FFmpeg's on the graphics card.
struct CardFrames {
    frames: D3d11Frames,
    /// A view of each texture, by its address. They keep the textures, so an address stays the same one's.
    views: HashMap<usize, ID3D11VideoProcessorOutputView>,
}

impl CardFrames {
    fn new(graphics: &GraphicsDevice, width: u32, height: u32) -> Result<Self> {
        // SAFETY: a valid device, whose context `GraphicsDevice` has protected.
        let frames = unsafe { D3d11Frames::new(graphics.device.as_raw(), width, height) }?;
        Ok(Self { frames, views: HashMap::new() })
    }

    fn draw(&mut self, processor: &mut GpuVideoProcessor, frame_number: u32, camera: Option<&CameraOverlay>) -> Result<Frame> {
        let frame = self.frames.take()?;
        let address = frame.d3d11_texture();
        let view = match self.views.entry(address as usize) {
            Entry::Occupied(view) => view.into_mut(),
            Entry::Vacant(place) => {
                // SAFETY: the texture of a frame that is still here, or null.
                let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&address) }.context("the picture has no texture")?;
                place.insert(processor.create_output_view(texture)?)
            }
        };
        processor.convert(view, frame_number, camera)?;
        Ok(frame)
    }
}

/// Brings the captured pictures to a [`FrameWriter`].
pub(crate) struct FrameBridge {
    path: FramePath,
    half_frame_ns: i64,
    writer: Option<FrameWriter>,
}

impl FrameBridge {
    pub(crate) fn new(
        graphics: &GraphicsDevice,
        options: &RecordingOptions,
        width: u32,
        height: u32,
        clock: Arc<RecordingClock>,
        mixer: Arc<AudioMixer>,
    ) -> Result<Self> {
        let (path, writer) = if options.is_gif() {
            (FramePath::Staged(Staged::bgra(graphics, width, height)?), FrameWriter::Gif(GifWriter::new(&options.output_path, width, height)?))
        } else {
            let settings = Mp4Settings::from_options(options, width, height)?;
            let sound = options.has_audio().then_some((mixer, clock));
            let temp_path = || temp_output_path(&options.output_path);
            let on_card = (graphics.has_video() && settings.video.takes_d3d11_of(graphics.vendor())).then(|| {
                let card = CardFrames::new(graphics, width, height)?;
                let mp4 = Mp4Writer::start_on_card(settings.clone(), &card.frames, temp_path(), options.output_path.clone(), sound.clone())?;
                Ok::<_, anyhow::Error>((FramePath::OnCard(card), FrameWriter::Mp4(mp4)))
            });
            match on_card {
                Some(Ok(opened)) => opened,
                other => {
                    if let Some(Err(e)) = other {
                        log::warn!("the encoder does not take pictures on the graphics card, so they are copied: {e:#}");
                    }
                    let nv12 = graphics.has_video().then(|| Staged::nv12(graphics, width, height, options.frames_per_second));
                    let staged = match nv12 {
                        Some(Ok(staged)) => staged,
                        other => {
                            if let Some(Err(e)) = other {
                                log::warn!("the graphics card does not convert the pictures, so the processor does: {e:#}");
                            }
                            Staged::bgra(graphics, width, height)?
                        }
                    };
                    (FramePath::Staged(staged), FrameWriter::Mp4(Mp4Writer::start(settings, &[], temp_path(), options.output_path.clone(), sound)?))
                }
            }
        };
        Ok(Self {
            path,
            half_frame_ns: 500_000_000 / i64::from(options.frames_per_second.max(1)),
            writer: Some(writer),
        })
    }

    /// Whether it needs a [`GpuVideoProcessor`] that converts to NV12.
    pub(crate) fn takes_nv12(&self) -> bool {
        match &self.path {
            FramePath::OnCard(_) => true,
            FramePath::Staged(staged) => staged.nv12.is_some(),
        }
    }

    #[cfg(test)]
    fn is_on_card(&self) -> bool {
        matches!(self.path, FramePath::OnCard(_))
    }

    pub(crate) fn encoder_info(&self) -> VideoEncoderInfo {
        match &self.writer {
            Some(FrameWriter::Mp4(mp4)) => mp4.info(),
            _ => GifWriter::encoder_info(),
        }
    }

    pub(crate) fn can_accept(&self) -> bool {
        match &self.writer {
            Some(FrameWriter::Mp4(mp4)) => mp4.can_accept(),
            _ => true,
        }
    }

    /// Writes the picture `processor` holds, with the camera's over it. `changed` says whether it isn't the one of the last
    /// call that returned true, as a GIF needs no other. False when a picture was dropped, which can be the one before.
    pub(crate) fn write_frame(
        &mut self,
        processor: &mut GpuVideoProcessor,
        frame_number: u32,
        camera: Option<&CameraOverlay>,
        timestamp_ns: i64,
        changed: bool,
    ) -> Result<bool> {
        let writer = self.writer.as_mut().context("the recording is already finished")?;
        // The middle of the frame: its start, rounded down, counts as the frame before.
        let shown_ns = timestamp_ns + self.half_frame_ns;
        match (&mut self.path, &mut *writer) {
            (FramePath::OnCard(card), FrameWriter::Mp4(mp4)) => mp4.try_write_on_card(shown_ns, || card.draw(processor, frame_number, camera)),
            (FramePath::OnCard(_), FrameWriter::Gif(_)) => bail!("a GIF is written in main memory"),
            (FramePath::Staged(staged), writer) => {
                let delivered = staged.deliver(|picture, at| write_captured(writer, picture, at, false))?;
                let is_gif = matches!(writer, FrameWriter::Gif(_));
                if changed || !is_gif {
                    staged.copy(processor, frame_number, camera, if is_gif { timestamp_ns } else { shown_ns })?;
                }
                Ok(delivered)
            }
        }
    }

    pub(crate) fn finish(
        &mut self,
        duration_ns: i64,
        progress: impl FnMut(u8),
        aborted: impl Fn() -> bool,
    ) -> Result<()> {
        let mut writer = self.writer.take().context("the recording is already finished")?;
        if let FramePath::Staged(staged) = &mut self.path
            && !aborted()
            && let Err(e) = staged.deliver(|picture, at| write_captured(&mut writer, picture, at, true))
        {
            log::warn!("the last picture is missing: {e:#}");
        }
        match writer {
            FrameWriter::Gif(gif) => gif.finish(duration_ns, progress, aborted),
            FrameWriter::Mp4(mp4) => mp4.finish_with_duration(duration_ns, aborted()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::graphics::adapters;
    use super::*;
    use crate::mp4::tests::{SIZE, pictures};
    use std::time::Duration;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};

    /// Records two seconds of red, green, blue and white on each graphics card with those of `encoders` that are of its
    /// maker (0 is any), and checks their colours and times.
    fn record_colours(encoders: &[(ScreenRecordVideoEncoder, u32, &str)], check: impl Fn(&FrameBridge)) {
        // As they are drawn and as they are read.
        const COLOURS: [([f32; 4], [u8; 3]); 4] =
            [([1.0, 0.0, 0.0, 1.0], [255, 0, 0]), ([0.0, 1.0, 0.0, 1.0], [0, 255, 0]), ([0.0, 0.0, 1.0, 1.0], [0, 0, 255]), ([1.0; 4], [255; 3])];
        let (width, height) = SIZE;
        let mut tried = 0;
        for adapter in adapters() {
            let graphics = GraphicsDevice::on(Some(adapter.cast().unwrap()), D3D_DRIVER_TYPE_UNKNOWN).unwrap();
            if !graphics.has_video() {
                continue;
            }
            for &(video_encoder, _, codec) in encoders.iter().filter(|(_, vendor, _)| [0, graphics.vendor()].contains(vendor)) {
                let dir = sharex_test_support::temp_dir("record-colours");
                let path = dir.join("a.mp4");
                let options = RecordingOptions { output_path: path.clone(), video_encoder, frames_per_second: 30, ..Default::default() };
                let clock = Arc::new(RecordingClock::new());
                clock.start(0);
                clock.stop_at(2_000_000_000);
                let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
                let mut bridge = FrameBridge::new(&graphics, &options, width, height, clock, mixer).unwrap();
                check(&bridge);
                let mut processor = GpuVideoProcessor::new(&graphics, width, height, 30, true, width, height).unwrap();
                for n in 0..60 {
                    while !bridge.can_accept() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    unsafe { graphics.context.ClearRenderTargetView(&processor.canvas_view, &COLOURS[n % 4].0) };
                    assert!(bridge.write_frame(&mut processor, n as u32, None, n as i64 * 1_000_000_000 / 30, true).unwrap());
                }
                bridge.finish(2_000_000_000, |_| {}, || false).unwrap();

                let shown = pictures(&path, codec);
                assert_eq!(shown.len(), 60, "{video_encoder:?}");
                for (n, (time, rgb)) in shown.iter().enumerate() {
                    let wanted = COLOURS[n % 4].1;
                    assert!((time - n as f64 / 30.0).abs() < 0.001, "{video_encoder:?} {n}: {time}");
                    assert!(rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 8), "{video_encoder:?} {n}: {rgb:?}, not {wanted:?}");
                }
                assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
                println!("{video_encoder:?} works on {:04x}", graphics.vendor());
                tried += 1;
            }
        }
        assert!(tried > 0, "no graphics card to try");
    }

    /// Each graphics card's own encoders take its pictures where they are, with their colours and at their times.
    #[test]
    #[ignore = "needs a graphics card"]
    fn pictures_stay_on_the_graphics_card() {
        let encoders = [
            (ScreenRecordVideoEncoder::FFmpegNvencH264, crate::sys::NVIDIA, "h264"),
            (ScreenRecordVideoEncoder::FFmpegNvencH265, crate::sys::NVIDIA, "hevc"),
            (ScreenRecordVideoEncoder::FFmpegAmfH264, crate::sys::AMD, "h264"),
            (ScreenRecordVideoEncoder::FFmpegAmfH265, crate::sys::AMD, "hevc"),
        ];
        record_colours(&encoders, |bridge| {
            assert!(bridge.is_on_card(), "the pictures are copied");
            assert!(bridge.encoder_info().is_gpu_surface_aware);
        });
    }

    /// The processor's encoders get pictures that the graphics card has converted, each with its own colours and time
    /// although it is read when the next one comes.
    #[test]
    #[ignore = "needs a graphics card"]
    fn pictures_are_converted_on_the_graphics_card() {
        let encoders = [(ScreenRecordVideoEncoder::FFmpegX264, 0, "h264"), (ScreenRecordVideoEncoder::FFmpegX265, 0, "hevc")];
        record_colours(&encoders, |bridge| assert!(bridge.takes_nv12() && !bridge.is_on_card()));
    }

    /// Windows' software adapter, which needs no graphics card.
    #[test]
    fn a_gif_leaves_out_pictures_that_did_not_change() {
        let graphics = GraphicsDevice::on(None, D3D_DRIVER_TYPE_WARP).unwrap();
        let dir = sharex_test_support::temp_dir("record-gif-unchanged");
        let options = RecordingOptions { output_path: dir.join("a.gif"), frames_per_second: 10, ..Default::default() };
        let clock = Arc::new(RecordingClock::new());
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
        let mut bridge = FrameBridge::new(&graphics, &options, 32, 16, clock, mixer).unwrap();
        let mut processor = GpuVideoProcessor::new(&graphics, 32, 16, 10, bridge.takes_nv12(), 32, 16).unwrap();
        let (red, green, blue) = ([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        // Green is said not to be a change, so it is never read.
        for (n, (colour, changed)) in [(red, true), (green, false), (green, false), (blue, true), (green, false), (red, true)].into_iter().enumerate() {
            unsafe { graphics.context.ClearRenderTargetView(&processor.canvas_view, &colour) };
            assert!(bridge.write_frame(&mut processor, n as u32, None, n as i64 * 100_000_000, changed).unwrap());
        }
        bridge.finish(900_000_000, |_| {}, || false).unwrap();

        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = decoder.read_info(std::fs::File::open(&options.output_path).unwrap()).unwrap();
        let mut shown = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            shown.push((frame.delay, [frame.buffer[0], frame.buffer[1], frame.buffer[2]]));
        }
        assert_eq!(shown, [(30, [255, 0, 0]), (20, [0, 0, 255]), (40, [255, 0, 0])]);
    }
}
