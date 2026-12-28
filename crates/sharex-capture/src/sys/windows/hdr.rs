//! HDR displays' own frames for the screenshot colour correction (`HDRScreenCapture.ApplyColorCorrection`): DXGI
//! Desktop Duplication of each HDR output the capture crosses, read back through a staging texture, tone-mapped by
//! Windows' WIC tone mapper where the system has one (Windows 11 24H2 and later), else by ShareX's own curve.

// The COM declarations below keep the SDK's method names.
#![allow(non_snake_case)]

use crate::hdr::{self, CorrectedOutput, HdrFormat, HdrFrame, Rotation};
use crate::PixelRect;
use super::display_names::{active_paths, source_gdi_name};
use super::from_wide;
use anyhow::{anyhow, Context, Result};
use image::RgbaImage;
use std::ffi::c_void;
use windows::core::{interface, Interface, GUID, HRESULT};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_SDR_WHITE_LEVEL,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication, IDXGIResource,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTPUT_DESC1,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppR10G10B10A2HDR10, GUID_WICPixelFormat64bppRGBAHalf,
    IWICBitmapSource, IWICBitmapSource_Impl, IWICImagingFactory, IWICImagingFactory_Impl, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const FRAME_ACQUIRE_TIMEOUT_MS: u32 = 500;
const MAX_FRAME_ACQUIRE_ATTEMPTS: usize = 3;

// The WIC tone mapper is newer than the metadata windows-rs is built from; its interfaces as `wincodec.h` (SDK
// 10.0.26100) declares them. `IWICImagingFactory2` is declared only for its one method, so the vtable lines up.
#[interface("7b816b45-1996-4476-b132-de9e247c8af0")]
unsafe trait IWICImagingFactory2Base: IWICImagingFactory {
    fn CreateImageEncoder(&self, d2d_device: *mut c_void, encoder: *mut *mut c_void) -> HRESULT;
}

#[interface("489b3d8b-624a-4258-b678-7eece70f299d")]
unsafe trait IWICImagingFactory3: IWICImagingFactory2Base {
    fn CreateBitmapToneMapper(&self, tone_mapper: *mut *mut c_void) -> HRESULT;
}

#[interface("44728ded-1edf-4fe9-b50b-c89a264c9439")]
unsafe trait IWICBitmapToneMapper: IWICBitmapSource {
    fn InitializeForHdrTarget(&self, source: *mut c_void, format: *const GUID, luminance: f32, white_level: f32, mode: i32) -> HRESULT;
    fn InitializeForSdrTarget(&self, source: *mut c_void, format: *const GUID, mode: i32) -> HRESULT;
}

/// `WICBitmapToneMappingMode_Default`.
const TONE_MAPPING_MODE_DEFAULT: i32 = 1;

/// The corrected frames of the HDR displays `rect` crosses. Displays that fail are left out, as ShareX logs and skips
/// them.
pub fn corrected_outputs(rect: PixelRect) -> Vec<CorrectedOutput> {
    let _com = Com::init();
    // `DuplicateOutput1` answers DXGI_ERROR_UNSUPPORTED to a thread that is not per-monitor DPI aware (v2).
    let _dpi = DpiAware::per_monitor_v2();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    let mut corrected = Vec::new();
    let mut a = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(a) } {
        a += 1;
        let mut device: Option<(ID3D11Device, ID3D11DeviceContext)> = None;
        let mut o = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(o) } {
            o += 1;
            let Ok(desc) = output.cast::<IDXGIOutput6>().and_then(|o6| unsafe { o6.GetDesc1() }) else { continue };
            let bounds = output_bounds(&desc);
            if !is_hdr_output(&desc) || rect.intersect(&bounds).is_none() {
                continue;
            }
            if device.is_none() {
                match create_device(&adapter) {
                    Ok(d) => device = Some(d),
                    Err(e) => {
                        log::warn!("HDR capture: {e:#}");
                        break;
                    }
                }
            }
            let Some((device, context)) = &device else { break };
            match capture_output(&output, &desc, device, context) {
                Ok(Some(c)) => corrected.push(c),
                Ok(None) => {}
                Err(e) => log::warn!("HDR capture failed for a display output: {e:#}"),
            }
        }
    }
    corrected
}

/// `IsHdrOutput`: on the desktop, scanning out BT.2020 with the PQ curve.
fn is_hdr_output(desc: &DXGI_OUTPUT_DESC1) -> bool {
    desc.AttachedToDesktop.as_bool() && desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
}

fn output_bounds(desc: &DXGI_OUTPUT_DESC1) -> PixelRect {
    let r = desc.DesktopCoordinates;
    PixelRect { x: r.left, y: r.top, width: (r.right - r.left).max(0) as u32, height: (r.bottom - r.top).max(0) as u32 }
}

fn create_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .context("D3D11CreateDevice")?;
    Ok((device.context("no device")?, context.context("no device context")?))
}

/// A duplicated frame, released when dropped.
struct AcquiredFrame<'a> {
    duplication: &'a IDXGIOutputDuplication,
    resource: IDXGIResource,
}

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.duplication.ReleaseFrame() };
    }
}

/// `TryAcquireDesktopFrame`: a new duplication can first report a pointer-only update, whose texture holds no desktop
/// image yet; that frame is skipped.
fn acquire_frame(duplication: &IDXGIOutputDuplication) -> Option<AcquiredFrame<'_>> {
    for _ in 0..MAX_FRAME_ACQUIRE_ATTEMPTS {
        let _ = unsafe { DwmFlush() };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        unsafe { duplication.AcquireNextFrame(FRAME_ACQUIRE_TIMEOUT_MS, &mut info, &mut resource) }.ok()?;
        let Some(resource) = resource else {
            let _ = unsafe { duplication.ReleaseFrame() };
            continue;
        };
        let frame = AcquiredFrame { duplication, resource };
        if info.LastPresentTime != 0 {
            return Some(frame);
        }
    }
    None
}

/// `CaptureOutput`: the output's frame, converted, or `None` when it has no HDR frame to give.
fn capture_output(output: &IDXGIOutput, desc: &DXGI_OUTPUT_DESC1, device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Option<CorrectedOutput>> {
    let output5: IDXGIOutput5 = output.cast().context("IDXGIOutput5")?;
    let formats: [DXGI_FORMAT; 3] = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM];
    let duplication = unsafe { output5.DuplicateOutput1(device, 0, &formats) }.context("DuplicateOutput1")?;
    let Some(frame) = acquire_frame(&duplication) else { return Ok(None) };
    let texture: ID3D11Texture2D = frame.resource.cast().context("the frame's texture")?;
    let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut tex_desc) };
    let format = match tex_desc.Format {
        DXGI_FORMAT_R16G16B16A16_FLOAT => HdrFormat::ScRgb16,
        DXGI_FORMAT_R10G10B10A2_UNORM => HdrFormat::Hdr10,
        _ => return Ok(None),
    };
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
        ..tex_desc
    };
    let mut staging = None;
    unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }.context("the staging texture")?;
    let staging = staging.context("no staging texture")?;
    unsafe { context.CopyResource(&staging, &texture) };
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.context("mapping the frame")?;
    let (width, height, pitch) = (tex_desc.Width, tex_desc.Height, mapped.RowPitch as usize);
    // SAFETY: the mapped staging texture holds `height` rows `RowPitch` bytes apart until it is unmapped below.
    let data = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, pitch * height as usize) };
    let hdr_frame = HdrFrame { data, pitch, width, height, format };
    let converted = if hdr_frame.is_complete() {
        let white = sdr_white_scale(&from_wide(&desc.DeviceName));
        let (tone_mapped, reference) = match wic_tone_map(&hdr_frame) {
            Ok(tone) => (tone, Some(hdr::convert_to_sdr_reference(&hdr_frame, white))),
            Err(e) => {
                log::debug!("the WIC tone mapper is not available ({e:#}); using ShareX's own curve");
                (hdr::convert_to_srgb(&hdr_frame, white, hdr::peak_nits(desc.MaxLuminance)), None)
            }
        };
        Some((tone_mapped, reference))
    } else {
        None
    };
    unsafe { context.Unmap(&staging, 0) };
    drop(frame);
    let Some((tone_mapped, reference)) = converted else { return Ok(None) };
    let rotation = match desc.Rotation {
        DXGI_MODE_ROTATION_ROTATE90 => Rotation::Rotate90,
        DXGI_MODE_ROTATION_ROTATE180 => Rotation::Rotate180,
        DXGI_MODE_ROTATION_ROTATE270 => Rotation::Rotate270,
        _ => Rotation::None,
    };
    let tone_mapped = hdr::rotate(tone_mapped, rotation);
    let reference = reference.map(|r| hdr::rotate(r, rotation));
    let bounds = output_bounds(desc);
    if tone_mapped.dimensions() != (bounds.width, bounds.height) {
        return Ok(None);
    }
    Ok(Some(CorrectedOutput { bounds, tone_mapped, reference }))
}

/// `ConvertWithWindowsToneMapper`: WIC's tone mapper to 8-bit sRGB.
fn wic_tone_map(frame: &HdrFrame) -> Result<RgbaImage> {
    let source_format = match frame.format {
        HdrFormat::ScRgb16 => GUID_WICPixelFormat64bppRGBAHalf,
        HdrFormat::Hdr10 => GUID_WICPixelFormat32bppR10G10B10A2HDR10,
        HdrFormat::Extended16 { .. } => anyhow::bail!("Windows has no frames in this format"),
    };
    let factory: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.context("the WIC factory")?;
    let factory3: IWICImagingFactory3 = factory.cast().context("IWICImagingFactory3")?;
    let size = frame.pitch * frame.height as usize;
    let source = unsafe { factory.CreateBitmapFromMemory(frame.width, frame.height, &source_format, frame.pitch as u32, &frame.data[..size]) }
        .context("the WIC source bitmap")?;
    let mut raw = std::ptr::null_mut();
    unsafe { factory3.CreateBitmapToneMapper(&mut raw) }.ok().context("CreateBitmapToneMapper")?;
    anyhow::ensure!(!raw.is_null(), "no tone mapper");
    // SAFETY: an owned reference the call handed out.
    let tone_mapper = unsafe { IWICBitmapToneMapper::from_raw(raw) };
    unsafe { tone_mapper.InitializeForSdrTarget(source.as_raw(), &GUID_WICPixelFormat32bppBGRA, TONE_MAPPING_MODE_DEFAULT) }
        .ok()
        .context("InitializeForSdrTarget")?;
    let source: IWICBitmapSource = tone_mapper.cast().context("the tone mapper's pixels")?;
    let stride = frame.width * 4;
    let mut bgra = vec![0u8; stride as usize * frame.height as usize];
    let rect = WICRect { X: 0, Y: 0, Width: frame.width as i32, Height: frame.height as i32 };
    unsafe { source.CopyPixels(&rect, stride, &mut bgra) }.context("CopyPixels")?;
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    RgbaImage::from_raw(frame.width, frame.height, bgra).ok_or_else(|| anyhow!("tone-mapped frame size"))
}

/// `DisplayConfigHelper.GetSdrWhiteScale`: the display's SDR content brightness over 80 nits, or 1.
fn sdr_white_scale(gdi_device_name: &str) -> f32 {
    for path in &active_paths() {
        if !source_gdi_name(path).is_some_and(|name| name.eq_ignore_ascii_case(gdi_device_name)) {
            continue;
        }
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            SDRWhiteLevel: 0,
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 && white.SDRWhiteLevel > 0 {
            return white.SDRWhiteLevel as f32 / 1000.0;
        }
    }
    1.0
}

/// Per-monitor (v2) DPI awareness on this thread, the previous one back when dropped.
struct DpiAware(DPI_AWARENESS_CONTEXT);

impl DpiAware {
    fn per_monitor_v2() -> DpiAware {
        DpiAware(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DpiAware {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// COM on this thread for WIC, undone when dropped if this call set it up.
struct Com(bool);

impl Com {
    fn init() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
