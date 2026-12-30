//! HDR displays' own frames for the screenshot colour correction (`HDRScreenCapture.ApplyColorCorrection`): DXGI
//! Desktop Duplication of each HDR output the capture crosses, read back through a staging texture and merged into the
//! capture by [`hdr::correct`]. ShareX tone-maps with Windows' WIC tone mapper where there is one; that alone takes
//! about 0.3 s on a 4K display and makes highlights darker than the white next to them, so its own curve is used here.

use crate::hdr::{self, HdrDisplay, HdrFormat, HdrFrame, Rotation};
use crate::PixelRect;
use super::display_names::{active_paths, source_gdi_name};
use super::from_wide;
use anyhow::{Context, Result};
use image::RgbaImage;
use std::sync::{Mutex, PoisonError};
use windows::core::Interface;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_SDR_WHITE_LEVEL,
};
use windows::Win32::Foundation::LUID;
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
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const FRAME_ACQUIRE_TIMEOUT_MS: u32 = 500;
const MAX_FRAME_ACQUIRE_ATTEMPTS: usize = 3;

/// An adapter's D3D11 device, kept between captures: making one is the slowest step of reading a frame.
struct Device {
    adapter: LUID,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

// SAFETY: D3D11 objects belong to no thread. The device may be used from any at once; its immediate context from one at
// a time, which the lock around `DEVICES` sees to.
unsafe impl Send for Device {}

/// Only adapters with an HDR display have one. Locked while a display is read and corrected: a process can also
/// duplicate a display only once at a time.
static DEVICES: Mutex<Vec<Device>> = Mutex::new(Vec::new());

/// The device of `adapter`: the kept one, or a new one when there is none or it was lost (driver update, GPU reset).
fn device_for<'a>(devices: &'a mut Vec<Device>, adapter: &IDXGIAdapter1) -> Result<&'a Device> {
    let luid = unsafe { adapter.GetDesc1() }.context("the adapter's description")?.AdapterLuid;
    devices.retain(|d| unsafe { d.device.GetDeviceRemovedReason() }.is_ok());
    let at = match devices.iter().position(|d| d.adapter == luid) {
        Some(at) => at,
        None => {
            let (device, context) = create_device(adapter)?;
            devices.push(Device { adapter: luid, device, context });
            devices.len() - 1
        }
    };
    Ok(&devices[at])
}

/// Corrects the parts of `image` (whose top left pixel is at `origin` on the desktop) on HDR displays. Whether any was;
/// displays that fail are left out, as ShareX logs and skips them.
pub fn correct(image: &mut RgbaImage, origin: (i32, i32)) -> bool {
    let rect = PixelRect { x: origin.0, y: origin.1, width: image.width(), height: image.height() };
    // `DuplicateOutput1` answers DXGI_ERROR_UNSUPPORTED to a thread that is not per-monitor DPI aware (v2).
    let _dpi = DpiAware::per_monitor_v2();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return false };
    let mut corrected = false;
    let mut a = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(a) } {
        a += 1;
        let mut o = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(o) } {
            o += 1;
            let Ok(desc) = output.cast::<IDXGIOutput6>().and_then(|o6| unsafe { o6.GetDesc1() }) else { continue };
            if !is_hdr_output(&desc) || rect.intersect(&output_bounds(&desc)).is_none() {
                continue;
            }
            let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
            let device = match device_for(&mut devices, &adapter) {
                Ok(device) => device,
                Err(e) => {
                    log::warn!("HDR capture: {e:#}");
                    break;
                }
            };
            match correct_output(image, origin, &output, &desc, device) {
                Ok(done) => corrected |= done,
                Err(e) => {
                    log::warn!("HDR capture failed for a display output: {e:#}");
                    // The next capture starts from a new device, in case this one is what failed.
                    devices.clear();
                }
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

/// `CaptureOutput`: corrects `image` from the output's frame; `false` when it has no HDR frame to give.
fn correct_output(image: &mut RgbaImage, origin: (i32, i32), output: &IDXGIOutput, desc: &DXGI_OUTPUT_DESC1, device: &Device) -> Result<bool> {
    let Some(shot) = read_output(output, device)? else { return Ok(false) };
    let display = HdrDisplay {
        bounds: output_bounds(desc),
        rotation: match desc.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Rotation::Rotate90,
            DXGI_MODE_ROTATION_ROTATE180 => Rotation::Rotate180,
            DXGI_MODE_ROTATION_ROTATE270 => Rotation::Rotate270,
            _ => Rotation::None,
        },
        sdr_white_scale: sdr_white_scale(&from_wide(&desc.DeviceName)),
        peak_nits: hdr::peak_nits(desc.MaxLuminance),
    };
    Ok(hdr::correct(image, origin, &shot.frame(), &display))
}

/// A frame read back from the GPU, mapped until dropped.
struct MappedFrame<'a> {
    context: &'a ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    mapped: D3D11_MAPPED_SUBRESOURCE,
    width: u32,
    height: u32,
    format: HdrFormat,
}

impl MappedFrame<'_> {
    fn frame(&self) -> HdrFrame<'_> {
        let pitch = self.mapped.RowPitch as usize;
        // SAFETY: the mapped staging texture holds `height` rows `RowPitch` bytes apart until it is unmapped on drop.
        let data = unsafe { std::slice::from_raw_parts(self.mapped.pData as *const u8, pitch * self.height as usize) };
        HdrFrame { data, pitch, width: self.width, height: self.height, format: self.format }
    }
}

impl Drop for MappedFrame<'_> {
    fn drop(&mut self) {
        if let Some(staging) = self.staging.take() {
            unsafe { self.context.Unmap(&staging, 0) };
        }
        // The kept device frees released textures (64 MB for a 4K frame) only when its commands are flushed.
        unsafe { self.context.Flush() };
    }
}

/// The output's frame, or `None` when it has no HDR frame to give.
fn read_output<'a>(output: &IDXGIOutput, Device { device, context, .. }: &'a Device) -> Result<Option<MappedFrame<'a>>> {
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
    Ok(Some(MappedFrame { context, staging: Some(staging), mapped, width: tex_desc.Width, height: tex_desc.Height, format }))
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
