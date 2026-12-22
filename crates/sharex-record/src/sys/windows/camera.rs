//! Media Foundation webcam capture (`IMFSourceReader`) and GPU D3D11 camera PiP overlay compositor.

use super::devices::{enum_video_device_activates, mf_get_string};
use super::graphics::{CameraCircleShader, GraphicsDevice};
use super::layout::{
    compute_camera_source_rect, score_camera_mode,
    unpack_mf_ratio, video_processor_color_space_bits,
};
use crate::camera_overlay::camera_overlay_rect;
use crate::{CameraCaptureInfo, PixelRect, RecordingOptions};
use anyhow::{Context, Result, bail};
use sharex_core::enums::CameraOverlayShape;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_YUY2, DXGI_RATIONAL,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaBuffer,
    IMFMediaEvent, IMFMediaSource, IMFMediaType, IMFSample, IMFSourceReader,
    IMFSourceReaderCallback, IMFSourceReaderCallback_Impl, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ASYNC_CALLBACK, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateSourceReaderFromMediaSource,
    MFGetStrideForBitmapInfoHeader, MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_MJPG,
    MFVideoFormat_NV12, MFVideoFormat_RGB32, MFVideoFormat_YUY2,
};
use windows_core::{GUID, HRESULT, Interface, Ref, implement};

/// `MF_E_NO_MORE_TYPES` (`0xC00D36B9`).
const MF_E_NO_MORE_TYPES: HRESULT = HRESULT(0xC00D_36B9u32 as i32);

struct CameraCallbackState {
    reader: Option<IMFSourceReader>,
    latest: Option<IMFSample>,
    failure: Option<String>,
    stopped: bool,
}

// SAFETY: Access is serialized behind a `Mutex`; MF media samples and source readers are MTA COM objects.
unsafe impl Send for CameraCallbackState {}

#[implement(IMFSourceReaderCallback)]
struct SourceReaderCallback {
    state: Arc<Mutex<CameraCallbackState>>,
}

impl IMFSourceReaderCallback_Impl for SourceReaderCallback_Impl {
    fn OnReadSample(
        &self,
        hrstatus: HRESULT,
        _dwstreamindex: u32,
        dwstreamflags: u32,
        _lltimestamp: i64,
        psample: Ref<IMFSample>,
    ) -> windows_core::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.stopped {
            return Ok(());
        }
        if hrstatus.is_err() {
            state.failure = Some(format!(
                "Camera OnReadSample failed with HRESULT 0x{:08X}",
                hrstatus.0 as u32
            ));
            return Ok(());
        }
        let fatal_flags = (MF_SOURCE_READERF_ERROR.0
            | MF_SOURCE_READERF_ENDOFSTREAM.0
            | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) as u32;
        if (dwstreamflags & fatal_flags) != 0 {
            state.failure =
                Some("The camera stopped delivering frames or changed its capture format.".into());
            return Ok(());
        }
        if let Some(sample) = psample.as_ref() {
            state.latest = Some(sample.clone());
        }
        if let Some(reader) = &state.reader
            && let Err(err) = unsafe {
                reader.ReadSample(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    0,
                    None,
                    None,
                    None,
                    None,
                )
            }
        {
            state.failure = Some(format!("Camera ReadSample failed: {err}"));
        }
        Ok(())
    }

    fn OnFlush(&self, _dwstreamindex: u32) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnEvent(
        &self,
        _dwstreamindex: u32,
        _pevent: Ref<IMFMediaEvent>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
}

/// Asynchronous Media Foundation webcam capture keeping only the latest frame.
pub(crate) struct CameraCapture {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    _manager: IMFDXGIDeviceManager,
    state: Arc<Mutex<CameraCallbackState>>,
    started: bool,
    pub(crate) info: CameraCaptureInfo,
    pub(crate) subtype: GUID,
    pub(crate) stride: i32,
    pub(crate) yuv_matrix: u32,
    pub(crate) nominal_range: u32,
}

impl CameraCapture {
    pub(crate) fn new(graphics: &GraphicsDevice, options: &RecordingOptions) -> Result<Self> {
        let activates = enum_video_device_activates()?;
        let requested_id = options
            .camera_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut selected = None;
        let mut selected_name = String::new();
        for activate in activates {
            let attrs: IMFAttributes = activate.cast()?;
            let sym = mf_get_string(&attrs, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
                .unwrap_or_default();
            if requested_id.is_none_or(|id| sym.eq_ignore_ascii_case(id)) {
                selected_name =
                    mf_get_string(&attrs, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_default();
                selected = Some(activate);
                break;
            }
        }
        let Some(activate) = selected else {
            if requested_id.is_none() {
                bail!("No camera is available. Connect a camera or turn off the camera overlay.");
            } else {
                bail!(
                    "The selected camera is unavailable. Select another camera or turn off the camera overlay."
                );
            }
        };

        let source: IMFMediaSource =
            unsafe { activate.ActivateObject() }.context("activating camera IMFMediaSource")?;

        let mut reset_token = 0u32;
        let mut manager = None;
        unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager) }
            .context("MFCreateDXGIDeviceManager failed for camera")?;
        let manager = manager.context("MFCreateDXGIDeviceManager returned null")?;
        unsafe { manager.ResetDevice(&graphics.device, reset_token) }
            .context("IMFDXGIDeviceManager::ResetDevice failed for camera")?;

        let state = Arc::new(Mutex::new(CameraCallbackState {
            reader: None,
            latest: None,
            failure: None,
            stopped: false,
        }));
        let callback: IMFSourceReaderCallback = SourceReaderCallback {
            state: Arc::clone(&state),
        }
        .into();

        let mut attrs = None;
        unsafe { MFCreateAttributes(&mut attrs, 3) }.context("MFCreateAttributes for camera")?;
        let attrs = attrs.unwrap();
        unsafe {
            attrs.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
            attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        }

        let reader = unsafe { MFCreateSourceReaderFromMediaSource(&source, &attrs) }
            .context("MFCreateSourceReaderFromMediaSource failed")?;
        unsafe {
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;
        }

        let (info, subtype, stride, yuv_matrix, nominal_range) =
            configure_camera_format(&reader, &selected_name, options)?;

        state.lock().unwrap().reader = Some(reader.clone());

        Ok(Self {
            source,
            reader,
            _manager: manager,
            state,
            started: false,
            info,
            subtype,
            stride,
            yuv_matrix,
            nominal_range,
        })
    }

    pub(crate) fn start(&mut self) -> Result<()> {
        if self.started {
            return Ok(());
        }
        let guard = self.state.lock().unwrap();
        if guard.stopped {
            bail!("Camera capture has been stopped.");
        }
        unsafe {
            self.reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .context("initial camera ReadSample failed")?;
        self.started = true;
        Ok(())
    }

    pub(crate) fn failure(&self) -> Option<String> {
        self.state.lock().unwrap().failure.clone()
    }

    pub(crate) fn take_latest_frame(&self) -> Option<IMFSample> {
        self.state.lock().unwrap().latest.take()
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.stopped = true;
            state.latest = None;
            state.reader = None;
        }
        // Release the lock before Flush/Shutdown because queued MF callbacks may enter OnReadSample.
        let _ = unsafe { self.reader.Flush(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) };
        let _ = unsafe { self.source.Shutdown() };
    }
}

fn is_raw_camera_subtype(subtype: GUID) -> bool {
    subtype == MFVideoFormat_NV12 || subtype == MFVideoFormat_YUY2 || subtype == MFVideoFormat_RGB32
}

fn configure_camera_format(
    reader: &IMFSourceReader,
    name: &str,
    options: &RecordingOptions,
) -> Result<(CameraCaptureInfo, GUID, i32, u32, u32)> {
    let (req_w, req_h) = options.camera_resolution.dimensions();
    let mut modes: Vec<(IMFMediaType, f64)> = Vec::new();
    for idx in 0..512u32 {
        let mt = match unsafe {
            reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, idx)
        } {
            Ok(mt) => mt,
            Err(err) if err.code() == MF_E_NO_MORE_TYPES => break,
            Err(_) => continue,
        };
        let Ok(subtype) = (unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }) else {
            continue;
        };
        let is_raw = is_raw_camera_subtype(subtype);
        if !is_raw && subtype != MFVideoFormat_MJPG && subtype != MFVideoFormat_H264 {
            continue;
        }
        let Ok(size_packed) = (unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }) else {
            continue;
        };
        let (width, height) = unpack_mf_ratio(size_packed);
        if width < 2 || height < 2 || width > 4096 || height > 4096 || (width & 1) != 0 || (height & 1) != 0 {
            continue;
        }
        let Ok(rate_packed) = (unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE) }) else {
            continue;
        };
        let (num, den) = unpack_mf_ratio(rate_packed);
        let fps = (num as f64) / (den.max(1) as f64);
        let score = score_camera_mode(
            width,
            height,
            fps,
            is_raw,
            req_w,
            req_h,
            options.camera_frames_per_second,
        );
        modes.push((mt, score));
    }

    modes.sort_by(|a, b| a.1.total_cmp(&b.1));

    for (mt, _) in &modes {
        if unsafe {
            reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, mt)
        }
        .is_err()
        {
            continue;
        }
        let Ok(native_sub) = (unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }) else {
            continue;
        };
        if is_raw_camera_subtype(native_sub) {
            return read_selected_camera_format(reader, name);
        }
        let Ok(size_packed) = (unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }) else {
            continue;
        };
        let Ok(rate_packed) = (unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE) }) else {
            continue;
        };
        for decoded_sub in [MFVideoFormat_NV12, MFVideoFormat_YUY2, MFVideoFormat_RGB32] {
            let Ok(decoded) = (unsafe { MFCreateMediaType() }) else {
                continue;
            };
            let ok = unsafe {
                decoded.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).is_ok()
                    && decoded.SetGUID(&MF_MT_SUBTYPE, &decoded_sub).is_ok()
                    && decoded.SetUINT64(&MF_MT_FRAME_SIZE, size_packed).is_ok()
                    && decoded.SetUINT64(&MF_MT_FRAME_RATE, rate_packed).is_ok()
                    && reader
                        .SetCurrentMediaType(
                            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                            None,
                            &decoded,
                        )
                        .is_ok()
            };
            if ok {
                return read_selected_camera_format(reader, name);
            }
        }
    }

    bail!("The camera did not provide a supported NV12, YUY2, RGB32, MJPEG, or H.264 capture mode.")
}

fn read_selected_camera_format(
    reader: &IMFSourceReader,
    name: &str,
) -> Result<(CameraCaptureInfo, GUID, i32, u32, u32)> {
    let current =
        unsafe { reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) }
            .context("GetCurrentMediaType for camera")?;
    let subtype = unsafe { current.GetGUID(&MF_MT_SUBTYPE) }?;
    let (width, height) = unpack_mf_ratio(unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE) }?);
    let (num, den) = unpack_mf_ratio(unsafe { current.GetUINT64(&MF_MT_FRAME_RATE) }?);
    let fps = (num as f64) / (den.max(1) as f64);
    let format_name = if subtype == MFVideoFormat_NV12 {
        "NV12"
    } else if subtype == MFVideoFormat_YUY2 {
        "YUY2"
    } else {
        "RGB32"
    };
    let stride = match unsafe { current.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
        Ok(s) if s != 0 => s as i32,
        _ => unsafe { MFGetStrideForBitmapInfoHeader(subtype.data1, width) }
            .context("MFGetStrideForBitmapInfoHeader failed")?,
    };
    let yuv_matrix = match unsafe { current.GetUINT32(&MF_MT_YUV_MATRIX) } {
        Ok(m) if m != 0 => m,
        _ => {
            if height > 576 {
                1
            } else {
                2
            }
        }
    };
    let nominal_range = unsafe { current.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) }.unwrap_or(2);
    let info = CameraCaptureInfo {
        name: name.to_string(),
        width,
        height,
        frames_per_second: fps,
        pixel_format: format_name.to_string(),
    };
    Ok((info, subtype, stride, yuv_matrix, nominal_range))
}

/// Converts incoming camera samples to a reusable BGRA overlay tile (rectangle or antialiased circle).
pub(crate) struct CameraOverlay {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    info: CameraCaptureInfo,
    default_stride: i32,
    format: DXGI_FORMAT,
    row_bytes: usize,
    image_bytes: usize,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output: ID3D11VideoProcessorOutputView,
    texture: ID3D11Texture2D,
    circle_shader: Option<CameraCircleShader>,
    upload_texture: Option<ID3D11Texture2D>,
    upload_bytes: Vec<u8>,
    retained_sample: Option<IMFSample>,
    bounds: PixelRect,
    frame_number: u32,
    has_frame: bool,
}

impl CameraOverlay {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        graphics: &GraphicsDevice,
        info: CameraCaptureInfo,
        subtype: GUID,
        stride: i32,
        yuv_matrix: u32,
        nominal_range: u32,
        options: &RecordingOptions,
        recording_width: u32,
        recording_height: u32,
    ) -> Result<Self> {
        let format = if subtype == MFVideoFormat_NV12 {
            DXGI_FORMAT_NV12
        } else if subtype == MFVideoFormat_YUY2 {
            DXGI_FORMAT_YUY2
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };
        let bpp = if format == DXGI_FORMAT_NV12 {
            1usize
        } else if format == DXGI_FORMAT_YUY2 {
            2usize
        } else {
            4usize
        };
        let row_bytes = (info.width as usize)
            .checked_mul(bpp)
            .context("camera row bytes overflow")?;
        let image_bytes = if format == DXGI_FORMAT_NV12 {
            row_bytes
                .checked_mul(info.height as usize)
                .and_then(|n| n.checked_mul(3))
                .map(|n| n / 2)
                .context("camera image bytes overflow")?
        } else {
            row_bytes
                .checked_mul(info.height as usize)
                .context("camera image bytes overflow")?
        };
        let bounds = camera_overlay_rect(
            recording_width,
            recording_height,
            info.width,
            info.height,
            options.camera_position,
            options.camera_shape,
            options.camera_width_percent,
            options.camera_margin,
        );

        let video_device: ID3D11VideoDevice = graphics.device.cast()?;
        let video_context: ID3D11VideoContext = graphics.context.cast()?;
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: options.camera_frames_per_second,
                Denominator: 1,
            },
            InputWidth: info.width,
            InputHeight: info.height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: options.camera_frames_per_second,
                Denominator: 1,
            },
            OutputWidth: bounds.width,
            OutputHeight: bounds.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc) }
            .context("creating camera video processor enumerator")?;
        let in_support = unsafe { enumerator.CheckVideoProcessorFormat(format) }?;
        let out_support =
            unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM) }?;
        if (in_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32) == 0
            || (out_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32) == 0
        {
            bail!(
                "The GPU cannot process the camera's {} format.",
                info.pixel_format
            );
        }

        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .context("creating camera video processor")?;
        let circular = options.camera_shape == CameraOverlayShape::Circle;
        let bind_flags = (D3D11_BIND_RENDER_TARGET.0
            | if circular {
                D3D11_BIND_SHADER_RESOURCE.0
            } else {
                0
            }) as u32;
        let texture = graphics.create_texture(
            bounds.width,
            bounds.height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            bind_flags,
        )?;
        let ov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                &texture,
                &enumerator,
                &ov_desc,
                Some(&mut output),
            )
        }
        .context("creating camera output view")?;
        let output = output.unwrap();

        // Media Foundation and D3D11 assign opposite numeric values to full/limited nominal range.
        let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: video_processor_color_space_bits(
                0,
                if yuv_matrix == 1 { 1 } else { 0 },
                if nominal_range == 1 { 2 } else { 1 },
            ),
        };
        let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: video_processor_color_space_bits(0, 0, 2),
        };
        let (align_x, align_y) = if format == DXGI_FORMAT_NV12 {
            (2, 2)
        } else if format == DXGI_FORMAT_YUY2 {
            (2, 1)
        } else {
            (1, 1)
        };
        let src_crop = compute_camera_source_rect(info.width, info.height, circular, align_x, align_y);
        let src_rect = RECT {
            left: src_crop.x,
            top: src_crop.y,
            right: src_crop.right(),
            bottom: src_crop.bottom(),
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: bounds.width as i32,
            bottom: bounds.height as i32,
        };
        unsafe {
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
            video_context.VideoProcessorSetOutputAlphaFillMode(
                &processor,
                D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE,
                0,
            );
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst_rect));
        }

        let circle_shader = if circular {
            Some(CameraCircleShader::new(graphics, &texture)?)
        } else {
            None
        };

        Ok(Self {
            device: graphics.device.clone(),
            context: graphics.context.clone(),
            info,
            default_stride: stride,
            format,
            row_bytes,
            image_bytes,
            video_device,
            video_context,
            enumerator,
            processor,
            output,
            texture,
            circle_shader,
            upload_texture: None,
            upload_bytes: Vec::new(),
            retained_sample: None,
            bounds,
            frame_number: 0,
            has_frame: false,
        })
    }

    pub(crate) fn bounds(&self) -> PixelRect {
        self.bounds
    }

    pub(crate) fn has_frame(&self) -> bool {
        self.has_frame
    }

    pub(crate) fn composition_texture(&self, canvas: &ID3D11Texture2D) -> &ID3D11Texture2D {
        if let Some(shader) = &self.circle_shader {
            shader.compose(canvas, self.bounds)
        } else {
            &self.texture
        }
    }

    pub(crate) fn disable(&mut self) {
        self.has_frame = false;
        self.retained_sample = None;
    }

    pub(crate) fn update(&mut self, sample: IMFSample) -> Result<()> {
        let _previous = self.retained_sample.replace(sample.clone());
        let buf_count = unsafe { sample.GetBufferCount() }?;
        let buffer: IMFMediaBuffer = if buf_count == 1 {
            unsafe { sample.GetBufferByIndex(0) }?
        } else {
            unsafe { sample.ConvertToContiguousBuffer() }?
        };

        let mut subresource = 0u32;
        let mut gpu_tex: Option<ID3D11Texture2D> = None;
        if let Ok(dxgi_buf) = buffer.cast::<IMFDXGIBuffer>() {
            let mut raw_tex: *mut c_void = std::ptr::null_mut();
            if unsafe { dxgi_buf.GetResource(&ID3D11Texture2D::IID, &mut raw_tex) }.is_ok()
                && !raw_tex.is_null()
            {
                let tex: ID3D11Texture2D = unsafe { ID3D11Texture2D::from_raw(raw_tex) };
                let cam_dev = unsafe { tex.GetDevice() }.ok();
                if cam_dev
                    .as_ref()
                    .is_some_and(|d| d.as_raw() == self.device.as_raw())
                {
                    subresource = unsafe { dxgi_buf.GetSubresourceIndex() }.unwrap_or(0);
                    gpu_tex = Some(tex);
                }
            }
        }

        let camera_tex = if let Some(tex) = gpu_tex {
            tex
        } else {
            self.upload_camera_buffer(&buffer)?;
            self.upload_texture.as_ref().unwrap().clone()
        };

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { camera_tex.GetDesc(&mut desc) };
        let mips = desc.MipLevels.max(1);
        let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: subresource % mips,
                    ArraySlice: subresource / mips,
                },
            },
        };
        let mut input = None;
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                &camera_tex,
                &self.enumerator,
                &iv_desc,
                Some(&mut input),
            )
        }
        .context("creating camera VP input view")?;
        let input = input.unwrap();

        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        }];
        let res = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                &self.output,
                self.frame_number,
                &streams,
            )
        };
        unsafe { ManuallyDrop::drop(&mut streams[0].pInputSurface) };
        res.context("camera VideoProcessorBlt failed")?;
        self.frame_number = self.frame_number.wrapping_add(1);
        self.has_frame = true;
        Ok(())
    }

    fn upload_camera_buffer(&mut self, buffer: &IMFMediaBuffer) -> Result<()> {
        if self.upload_texture.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: self.info.width,
                Height: self.info.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: self.format,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: windows::Win32::Graphics::Direct3D11::D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .context("creating camera CPU upload texture")?;
            self.upload_texture = tex;
        }
        if self.upload_bytes.len() != self.image_bytes {
            self.upload_bytes.resize(self.image_bytes, 0);
        }

        if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
            let mut scanline: *mut u8 = std::ptr::null_mut();
            let mut pitch = 0i32;
            unsafe { buf2d.Lock2D(&mut scanline, &mut pitch) }?;
            let copy_res = self.copy_rows(scanline, pitch);
            let _ = unsafe { buf2d.Unlock2D() };
            copy_res?;
        } else {
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut cur_len = 0u32;
            unsafe { buffer.Lock(&mut data, None, Some(&mut cur_len)) }?;
            let copy_res = (|| -> Result<()> {
                let pitch = self.default_stride;
                let abs_pitch = pitch.unsigned_abs() as usize;
                let rows = if self.format == DXGI_FORMAT_NV12 {
                    (self.info.height as usize) * 3 / 2
                } else {
                    self.info.height as usize
                };
                if abs_pitch < self.row_bytes
                    || (abs_pitch as u64).saturating_mul(rows as u64) > (cur_len as u64)
                {
                    bail!("The camera delivered a truncated video frame or invalid stride.");
                }
                let top = if pitch < 0 {
                    unsafe { data.add(((self.info.height as usize) - 1) * abs_pitch) }
                } else {
                    data
                };
                self.copy_rows(top, pitch)
            })();
            let _ = unsafe { buffer.Unlock() };
            copy_res?;
        }

        let upload = self.upload_texture.as_ref().unwrap();
        unsafe {
            self.context.UpdateSubresource(
                upload,
                0,
                None,
                self.upload_bytes.as_ptr() as *const c_void,
                self.row_bytes as u32,
                0,
            );
        }
        Ok(())
    }

    fn copy_rows(&mut self, top: *const u8, pitch: i32) -> Result<()> {
        let abs_pitch = (pitch as i64).unsigned_abs() as usize;
        if abs_pitch < self.row_bytes || (self.format == DXGI_FORMAT_NV12 && pitch < 0) {
            bail!("The camera delivered an unsupported video stride.");
        }
        let h = self.info.height as usize;
        for row in 0..h {
            let src_ptr = unsafe { top.offset((row as isize) * (pitch as isize)) };
            let src = unsafe { std::slice::from_raw_parts(src_ptr, self.row_bytes) };
            let dst = &mut self.upload_bytes[row * self.row_bytes..(row + 1) * self.row_bytes];
            dst.copy_from_slice(src);
        }
        if self.format == DXGI_FORMAT_NV12 {
            for row in 0..(h / 2) {
                let src_ptr = unsafe { top.offset(((h + row) as isize) * (pitch as isize)) };
                let src = unsafe { std::slice::from_raw_parts(src_ptr, self.row_bytes) };
                let dst = &mut self.upload_bytes
                    [(h + row) * self.row_bytes..(h + row + 1) * self.row_bytes];
                dst.copy_from_slice(src);
            }
        }
        Ok(())
    }
}
