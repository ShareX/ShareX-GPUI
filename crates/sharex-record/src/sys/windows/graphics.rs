//! D3D11 device, HDR display color inspection, HLSL tone-mapping and circle shaders, and GPU video processor.

use super::camera::CameraOverlay;
use super::layout::{
    MonitorColorInfo, compute_video_dest_rect, map_overlay_to_dest_rect,
    sdr_white_scale_from_milli, video_processor_color_space_bits,
};
use crate::PixelRect;
use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::mem::{ManuallyDrop, size_of};
use std::sync::OnceLock;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_ENABLE_STRICTNESS, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_YCbCrA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CAPS,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VIEWPORT,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice,
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput, IDXGIOutput6,
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows_core::{Interface, PCSTR};

/// Shared D3D11 device, immediate context, and WinRT `IDirect3DDevice` bridge.
pub(crate) struct GraphicsDevice {
    pub(crate) device: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
    pub(crate) winrt_device: IDirect3DDevice,
}

impl GraphicsDevice {
    pub(crate) fn new(monitor: HMONITOR) -> Result<Self> {
        let adapter = find_output(monitor).map(|(adapter, _)| adapter);
        let adapter_base: Option<IDXGIAdapter> =
            adapter.as_ref().and_then(|a| a.cast().ok());
        let driver_type = if adapter_base.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };
        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        unsafe {
            D3D11CreateDevice(
                adapter_base.as_ref(),
                driver_type,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .context("D3D11CreateDevice failed")?;

        let device = device.context("D3D11CreateDevice returned null device")?;
        let context = context.context("D3D11CreateDevice returned null context")?;
        let multithread: ID3D11Multithread = context
            .cast()
            .context("querying ID3D11Multithread on device context")?;
        unsafe {
            let _ = multithread.SetMultithreadProtected(true);
        }

        let dxgi_device: IDXGIDevice = device.cast().context("querying IDXGIDevice")?;
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
            .context("CreateDirect3D11DeviceFromDXGIDevice failed")?;
        let winrt_device: IDirect3DDevice = inspectable
            .cast()
            .context("casting WinRT IDirect3DDevice")?;

        Ok(Self {
            device,
            context,
            winrt_device,
        })
    }

    pub(crate) fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        bind_flags: u32,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind_flags,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .context("CreateTexture2D failed")?;
        texture.context("CreateTexture2D returned null texture")
    }

    pub(crate) fn create_staging_bgra(&self, width: u32, height: u32) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .context("CreateTexture2D (staging) failed")?;
        texture.context("CreateTexture2D (staging) returned null texture")
    }
}

/// The adapter and output that scan out `monitor`, or none when DXGI lists no output for it.
fn find_output(monitor: HMONITOR) -> Option<(IDXGIAdapter1, IDXGIOutput)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut i = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        let mut j = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(j) } {
            if let Ok(desc) = unsafe { output.GetDesc() }
                && desc.Monitor == monitor
            {
                return Some((adapter, output));
            }
            j += 1;
        }
        i += 1;
    }
    None
}

/// Queries whether `monitor` is scanning out HDR BT.2020 PQ and fetches its Windows SDR white level.
pub(crate) fn query_monitor_color_info(monitor: HMONITOR) -> MonitorColorInfo {
    let Some((_, output)) = find_output(monitor) else {
        return MonitorColorInfo::SDR;
    };
    let Ok(output6) = output.cast::<IDXGIOutput6>() else {
        return MonitorColorInfo::SDR;
    };
    let Ok(desc1) = (unsafe { output6.GetDesc1() }) else {
        return MonitorColorInfo::SDR;
    };
    if desc1.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return MonitorColorInfo::SDR;
    }
    let device_name = utf16_z_to_string(&desc1.DeviceName);
    let white_scale = query_sdr_white_scale(&device_name);
    MonitorColorInfo::from_dxgi(desc1.MaxLuminance, white_scale)
}

fn query_sdr_white_scale(device_name: &str) -> f32 {
    let mut path_count = 0u32;
    let mut mode_count = 0u32;
    let err = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    };
    if err.0 != 0 || path_count == 0 {
        return 1.0;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    let err = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if err.0 != 0 {
        return 1.0;
    }
    for path in &paths[..path_count as usize] {
        let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            viewGdiDeviceName: [0; 32],
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut source_name.header) } != 0 {
            continue;
        }
        let gdi_name = utf16_z_to_string(&source_name.viewGdiDeviceName);
        if !gdi_name.eq_ignore_ascii_case(device_name) {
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
        if unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 && white.SDRWhiteLevel > 0
        {
            return sdr_white_scale_from_milli(white.SDRWhiteLevel);
        }
    }
    1.0
}

fn utf16_z_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Compiles HLSL with Windows' built-in `d3dcompiler_47.dll` (`D3DCompile`).
pub(crate) fn compile_hlsl(
    source: &str,
    name: &str,
    entry_point: &str,
    target: &str,
) -> Result<Vec<u8>> {
    let c_name = CString::new(name)?;
    let c_entry = CString::new(entry_point)?;
    let c_target = CString::new(target)?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let res = unsafe {
        D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            PCSTR(c_name.as_ptr() as *const u8),
            None,
            None,
            PCSTR(c_entry.as_ptr() as *const u8),
            PCSTR(c_target.as_ptr() as *const u8),
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(err) = res {
        let msg = errors
            .as_ref()
            .map(|blob| unsafe {
                let bytes = std::slice::from_raw_parts(
                    blob.GetBufferPointer() as *const u8,
                    blob.GetBufferSize(),
                );
                String::from_utf8_lossy(bytes).into_owned()
            })
            .unwrap_or_default();
        bail!("Could not compile {name} ({entry_point}/{target}) shader: {msg} ({err})");
    }
    let blob = code.context("D3DCompile returned no bytecode")?;
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
    };
    Ok(bytes.to_vec())
}

/// The shaders of a pass that draws one triangle over the whole viewport, with the rasterizer state it takes.
struct ShaderStages {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    rasterizer: ID3D11RasterizerState,
}

impl ShaderStages {
    /// The `VS` and `PS` entry points of `hlsl`, compiled once into `code`.
    fn new(graphics: &GraphicsDevice, code: &OnceLock<(Vec<u8>, Vec<u8>)>, hlsl: &str, name: &str) -> Result<Self> {
        if code.get().is_none() {
            let compiled = (compile_hlsl(hlsl, name, "VS", "vs_5_0")?, compile_hlsl(hlsl, name, "PS", "ps_5_0")?);
            let _ = code.set(compiled);
        }
        let (vertex_code, pixel_code) = code.get().unwrap();

        let (mut vertex, mut pixel, mut rasterizer) = (None, None, None);
        let rasterizer_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            ..Default::default()
        };
        unsafe {
            let device = &graphics.device;
            device.CreateVertexShader(vertex_code, None, Some(&mut vertex)).with_context(|| format!("creating the {name} vertex shader"))?;
            device.CreatePixelShader(pixel_code, None, Some(&mut pixel)).with_context(|| format!("creating the {name} pixel shader"))?;
            device.CreateRasterizerState(&rasterizer_desc, Some(&mut rasterizer)).with_context(|| format!("creating the {name} rasterizer state"))?;
        }
        Ok(Self { vertex: vertex.unwrap(), pixel: pixel.unwrap(), rasterizer: rasterizer.unwrap() })
    }

    /// Sets the pass up in `context` for `Draw(3, 0)`.
    unsafe fn bind(&self, context: &ID3D11DeviceContext) {
        unsafe {
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.RSSetState(&self.rasterizer);
        }
    }
}

const HDR_TONE_MAP_HLSL: &str = r#"
Texture2D<float4> source : register(t0);

cbuffer Constants : register(b0)
{
    float inversePaperWhite;
    float relativePeak;
    int2 offset;
};

struct Vertex { float4 position : SV_Position; };

Vertex VS(uint id : SV_VertexID)
{
    float2 uv = float2((id << 1) & 2, id & 2);
    Vertex output;
    output.position = float4(uv.x * 2 - 1, 1 - uv.y * 2, 0, 1);
    return output;
}

static const float knee = 0.75;

float Shoulder(float value)
{
    if (value <= knee) return value;
    float peak = max(relativePeak, knee + 0.001);
    float normalized = saturate((value - knee) / (peak - knee));
    float strength = (peak - knee) / (1 - knee);
    return knee + (1 - knee) * strength * normalized / (1 + (strength - 1) * normalized);
}

float3 ToneMap(float3 color)
{
    float maximum = max(color.r, max(color.g, color.b));
    if (maximum <= 1) return color;
    float luminance = dot(color, float3(0.2126, 0.7152, 0.0722));
    float mapped = Shoulder(luminance);
    if (luminance > 0.00001) color *= mapped / luminance;
    maximum = max(color.r, max(color.g, color.b));
    if (maximum > 1)
    {
        float gray = saturate(mapped);
        float chroma = maximum > gray ? (1 - gray) / (maximum - gray) : 0;
        color = gray + (color - gray) * chroma;
    }
    return color;
}

float3 EncodeSrgb(float3 color)
{
    float3 low = color * 12.92;
    float3 high = 1.055 * pow(color, 1 / 2.4) - 0.055;
    return lerp(high, low, step(color, 0.0031308));
}

float4 PS(Vertex input) : SV_Target
{
    float3 color = source.Load(int3(int2(input.position.xy) - offset, 0)).rgb * inversePaperWhite;
    color = ToneMap(max(color, 0));
    return float4(EncodeSrgb(saturate(color)), 1);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct HdrConstants {
    inverse_paper_white: f32,
    relative_peak: f32,
    offset_x: i32,
    offset_y: i32,
}

/// GPU shader converting FP16 scRGB HDR capture frames to SDR sRGB BGRA.
pub(crate) struct HdrToneMapShader {
    context: ID3D11DeviceContext,
    multithread: ID3D11Multithread,
    stages: ShaderStages,
    constants: ID3D11Buffer,
}

impl HdrToneMapShader {
    pub(crate) fn new(graphics: &GraphicsDevice) -> Result<Self> {
        static CODE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
        let stages = ShaderStages::new(graphics, &CODE, HDR_TONE_MAP_HLSL, "HDR tone mapping")?;
        let multithread: ID3D11Multithread = graphics.context.cast()?;
        let buf_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<HdrConstants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut constants = None;
        unsafe { graphics.device.CreateBuffer(&buf_desc, None, Some(&mut constants)) }
            .context("creating HDR tone-map constant buffer")?;

        Ok(Self {
            context: graphics.context.clone(),
            multithread,
            stages,
            constants: constants.unwrap(),
        })
    }

    pub(crate) fn draw(
        &self,
        target: &ID3D11RenderTargetView,
        source: &ID3D11ShaderResourceView,
        destination: PixelRect,
        color: MonitorColorInfo,
    ) {
        let values = HdrConstants {
            inverse_paper_white: 1.0 / color.sdr_white_scale,
            relative_peak: color.relative_peak(),
            offset_x: destination.x,
            offset_y: destination.y,
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: destination.x as f32,
            TopLeftY: destination.y as f32,
            Width: destination.width as f32,
            Height: destination.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            self.multithread.Enter();
            self.context.UpdateSubresource(
                &self.constants,
                0,
                None,
                &values as *const HdrConstants as *const _,
                0,
                0,
            );
            self.stages.bind(&self.context);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            self.context
                .PSSetShaderResources(0, Some(&[Some(source.clone())]));
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.OMSetBlendState(None, None, u32::MAX);
            self.context
                .OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            self.context.Draw(3, 0);

            // Unbind before video processor or encoder reads the canvas.
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(Some(&[None]), None);
            self.multithread.Leave();
        }
    }
}

const CAMERA_CIRCLE_HLSL: &str = r#"
Texture2D camera : register(t0);
SamplerState linearClamp : register(s0);

struct Vertex { float4 position : SV_Position; float2 uv : TEXCOORD0; };

Vertex VS(uint id : SV_VertexID)
{
    Vertex output;
    output.uv = float2((id << 1) & 2, id & 2);
    output.position = float4(output.uv.x * 2 - 1, 1 - output.uv.y * 2, 0, 1);
    return output;
}

float4 PS(Vertex input) : SV_Target
{
    float distance = length(input.uv - 0.5);
    float coverage = saturate((0.5 - distance) / max(fwidth(distance), 0.000001) + 0.5);
    clip(coverage - 0.000001);
    return float4(camera.Sample(linearClamp, input.uv).rgb, coverage);
}
"#;

/// Antialiased circular camera overlay compositor operating on a camera-sized GPU tile.
pub(crate) struct CameraCircleShader {
    context: ID3D11DeviceContext,
    multithread: ID3D11Multithread,
    stages: ShaderStages,
    camera_view: ID3D11ShaderResourceView,
    target_view: ID3D11RenderTargetView,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    texture: ID3D11Texture2D,
}

impl CameraCircleShader {
    pub(crate) fn new(graphics: &GraphicsDevice, camera_texture: &ID3D11Texture2D) -> Result<Self> {
        static CODE: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
        let stages = ShaderStages::new(graphics, &CODE, CAMERA_CIRCLE_HLSL, "camera circle")?;
        let multithread: ID3D11Multithread = graphics.context.cast()?;
        let mut camera_view = None;
        unsafe {
            graphics
                .device
                .CreateShaderResourceView(camera_texture, None, Some(&mut camera_view))
        }
        .context("creating camera SRV")?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { camera_texture.GetDesc(&mut desc) };
        let texture = graphics.create_texture(
            desc.Width,
            desc.Height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_RENDER_TARGET.0 as u32,
        )?;
        let mut target_view = None;
        unsafe {
            graphics
                .device
                .CreateRenderTargetView(&texture, None, Some(&mut target_view))
        }
        .context("creating camera circle RTV")?;

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe {
            graphics
                .device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))
        }
        .context("creating camera circle sampler")?;

        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_SRC_ALPHA,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend = None;
        unsafe { graphics.device.CreateBlendState(&blend_desc, Some(&mut blend)) }
            .context("creating camera circle blend state")?;

        Ok(Self {
            context: graphics.context.clone(),
            multithread,
            stages,
            camera_view: camera_view.unwrap(),
            target_view: target_view.unwrap(),
            sampler: sampler.unwrap(),
            blend: blend.unwrap(),
            texture,
        })
    }

    pub(crate) fn compose(
        &self,
        canvas: &ID3D11Texture2D,
        bounds: PixelRect,
    ) -> &ID3D11Texture2D {
        let src_box = D3D11_BOX {
            left: bounds.x as u32,
            top: bounds.y as u32,
            front: 0,
            right: bounds.right() as u32,
            bottom: bounds.bottom() as u32,
            back: 1,
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: bounds.width as f32,
            Height: bounds.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            self.multithread.Enter();
            self.context
                .CopySubresourceRegion(&self.texture, 0, 0, 0, 0, canvas, 0, Some(&src_box));
            self.stages.bind(&self.context);
            self.context
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.OMSetBlendState(&self.blend, None, u32::MAX);
            self.context
                .OMSetRenderTargets(Some(&[Some(self.target_view.clone())]), None);
            self.context
                .PSSetShaderResources(0, Some(&[Some(self.camera_view.clone())]));
            self.context.Draw(3, 0);

            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(Some(&[None]), None);
            self.multithread.Leave();
        }
        &self.texture
    }
}

/// Manages the BGRA composition canvas and GPU BGRA -> limited-range BT.709 NV12 conversion.
pub(crate) struct GpuVideoProcessor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pub(crate) canvas: ID3D11Texture2D,
    pub(crate) canvas_view: ID3D11RenderTargetView,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) output_width: u32,
    pub(crate) output_height: u32,
    nv12: Option<Nv12Pipeline>,
    composite: Option<ID3D11Texture2D>,
    composite_input: Option<ID3D11VideoProcessorInputView>,
    camera_input: Option<ID3D11VideoProcessorInputView>,
    supports_camera_composition: bool,
    dest_rect: (i32, i32, i32, i32),
}

struct Nv12Pipeline {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
}

impl GpuVideoProcessor {
    pub(crate) fn new(
        graphics: &GraphicsDevice,
        width: u32,
        height: u32,
        fps: u32,
        convert_to_nv12: bool,
        output_width: u32,
        output_height: u32,
    ) -> Result<Self> {
        let output_width = if output_width > 0 { output_width } else { width };
        let output_height = if output_height > 0 {
            output_height
        } else {
            height
        };
        let canvas = graphics.create_texture(
            width,
            height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        )?;
        let mut canvas_view = None;
        unsafe {
            graphics
                .device
                .CreateRenderTargetView(&canvas, None, Some(&mut canvas_view))
        }
        .context("creating BGRA canvas RTV")?;
        let canvas_view = canvas_view.unwrap();

        let dest_rect = compute_video_dest_rect(width, height, output_width, output_height);
        let mut supports_camera_composition = false;
        let nv12 = if convert_to_nv12 {
            let video_device: ID3D11VideoDevice = graphics
                .device
                .cast()
                .context("GPU does not expose ID3D11VideoDevice")?;
            let video_context: ID3D11VideoContext = graphics
                .context
                .cast()
                .context("GPU does not expose ID3D11VideoContext")?;
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                InputWidth: width,
                InputHeight: height,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                OutputWidth: output_width,
                OutputHeight: output_height,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc) }
                .context("CreateVideoProcessorEnumerator failed")?;
            let support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12) }
                .context("CheckVideoProcessorFormat(NV12) failed")?;
            if (support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32) == 0 {
                bail!("The GPU cannot produce NV12 video surfaces.");
            }
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            unsafe { enumerator.GetVideoProcessorCaps(&mut caps) }
                .context("GetVideoProcessorCaps failed")?;
            supports_camera_composition =
                caps.MaxInputStreams >= 2 && caps.MaxStreamStates >= 2;

            let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
                .context("CreateVideoProcessor failed")?;

            let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut input = None;
            unsafe {
                video_device.CreateVideoProcessorInputView(
                    &canvas,
                    &enumerator,
                    &iv_desc,
                    Some(&mut input),
                )
            }
            .context("CreateVideoProcessorInputView(canvas) failed")?;
            let input = input.unwrap();

            let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: video_processor_color_space_bits(0, 1, 2),
            };
            let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: video_processor_color_space_bits(0, 1, 1),
            };
            let src_rect = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            let dst_r = RECT {
                left: dest_rect.0,
                top: dest_rect.1,
                right: dest_rect.2,
                bottom: dest_rect.3,
            };
            let tgt_r = RECT {
                left: 0,
                top: 0,
                right: output_width as i32,
                bottom: output_height as i32,
            };

            unsafe {
                video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
                video_context.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
                video_context.VideoProcessorSetStreamFrameFormat(
                    &processor,
                    0,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
                if dest_rect != (0, 0, output_width as i32, output_height as i32) {
                    let bg = D3D11_VIDEO_COLOR {
                        Anonymous: D3D11_VIDEO_COLOR_0 {
                            YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                                Y: 16.0 / 255.0,
                                Cb: 128.0 / 255.0,
                                Cr: 128.0 / 255.0,
                                A: 1.0,
                            },
                        },
                    };
                    video_context.VideoProcessorSetOutputBackgroundColor(&processor, true, &bg);
                }
                video_context.VideoProcessorSetStreamSourceRect(
                    &processor,
                    0,
                    true,
                    Some(&src_rect),
                );
                video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_r));
                video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&tgt_r));
            }

            Some(Nv12Pipeline {
                video_device,
                video_context,
                enumerator,
                processor,
                input,
            })
        } else {
            None
        };

        let proc = Self {
            device: graphics.device.clone(),
            context: graphics.context.clone(),
            canvas,
            canvas_view,
            width,
            height,
            output_width,
            output_height,
            nv12,
            composite: None,
            composite_input: None,
            camera_input: None,
            supports_camera_composition,
            dest_rect,
        };
        proc.clear();
        Ok(proc)
    }

    pub(crate) fn clear(&self) {
        unsafe {
            self.context
                .ClearRenderTargetView(&self.canvas_view, &[0.0, 0.0, 0.0, 1.0]);
        }
    }

    pub(crate) fn create_output_view(
        &self,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorOutputView> {
        let nv12 = self
            .nv12
            .as_ref()
            .context("NV12 pipeline not initialized")?;
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        unsafe {
            nv12.video_device.CreateVideoProcessorOutputView(
                texture,
                &nv12.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .context("CreateVideoProcessorOutputView failed")?;
        view.context("CreateVideoProcessorOutputView returned null")
    }

    fn ensure_composite_texture(&mut self) -> Result<&ID3D11Texture2D> {
        if self.composite.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: self.width,
                Height: self.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .context("creating composite BGRA texture")?;
            let tex = tex.unwrap();
            if let Some(nv12) = &self.nv12 {
                let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut input = None;
                unsafe {
                    nv12.video_device.CreateVideoProcessorInputView(
                        &tex,
                        &nv12.enumerator,
                        &iv_desc,
                        Some(&mut input),
                    )
                }
                .context("CreateVideoProcessorInputView(composite) failed")?;
                self.composite_input = input;
            }
            self.composite = Some(tex);
        }
        Ok(self.composite.as_ref().unwrap())
    }

    /// Returns the BGRA texture to read back for GIF encoding (composites camera overlay if active).
    pub(crate) fn get_bgra_frame(&mut self, camera: Option<&CameraOverlay>) -> Result<ID3D11Texture2D> {
        if let Some(cam) = camera
            && cam.has_frame()
        {
            let overlay = cam.composition_texture(&self.canvas).clone();
            let bounds = cam.bounds();
            self.ensure_composite_texture()?;
            let comp = self.composite.as_ref().unwrap();
            unsafe {
                self.context.CopyResource(comp, &self.canvas);
                self.context.CopySubresourceRegion(
                    comp,
                    0,
                    bounds.x as u32,
                    bounds.y as u32,
                    0,
                    &overlay,
                    0,
                    None,
                );
            }
            return Ok(comp.clone());
        }
        Ok(self.canvas.clone())
    }

    /// Converts the BGRA canvas (plus optional camera PiP overlay) into the NV12 output view.
    pub(crate) fn convert(
        &mut self,
        output: &ID3D11VideoProcessorOutputView,
        frame_number: u32,
        camera: Option<&CameraOverlay>,
    ) -> Result<()> {
        if let Some(cam) = camera
            && cam.has_frame()
        {
            let overlay_tex = cam.composition_texture(&self.canvas).clone();
            let bounds = cam.bounds();

            if self.supports_camera_composition {
                let try_multi = {
                    let nv12 = self.nv12.as_ref().context("NV12 pipeline not initialized")?;
                    if self.camera_input.is_none() {
                        let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                            FourCC: 0,
                            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                                Texture2D: D3D11_TEX2D_VPIV {
                                    MipSlice: 0,
                                    ArraySlice: 0,
                                },
                            },
                        };
                        let mut view = None;
                        unsafe {
                            nv12.video_device.CreateVideoProcessorInputView(
                                &overlay_tex,
                                &nv12.enumerator,
                                &iv_desc,
                                Some(&mut view),
                            )
                        }
                        .map(|_| {
                            let cam_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                                _bitfield: video_processor_color_space_bits(0, 0, 2),
                            };
                            let src_r = RECT {
                                left: 0,
                                top: 0,
                                right: bounds.width as i32,
                                bottom: bounds.height as i32,
                            };
                            let (dl, dt, dr, db) = map_overlay_to_dest_rect(
                                bounds,
                                self.width,
                                self.height,
                                self.dest_rect,
                            );
                            let dst_r = RECT {
                                left: dl,
                                top: dt,
                                right: dr,
                                bottom: db,
                            };
                            unsafe {
                                nv12.video_context.VideoProcessorSetStreamFrameFormat(
                                    &nv12.processor,
                                    1,
                                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                                );
                                nv12.video_context.VideoProcessorSetStreamAutoProcessingMode(
                                    &nv12.processor,
                                    1,
                                    false,
                                );
                                nv12.video_context.VideoProcessorSetStreamColorSpace(
                                    &nv12.processor,
                                    1,
                                    &cam_cs,
                                );
                                nv12.video_context.VideoProcessorSetStreamSourceRect(
                                    &nv12.processor,
                                    1,
                                    true,
                                    Some(&src_r),
                                );
                                nv12.video_context.VideoProcessorSetStreamDestRect(
                                    &nv12.processor,
                                    1,
                                    true,
                                    Some(&dst_r),
                                );
                            }
                            self.camera_input = view;
                        })
                    } else {
                        Ok(())
                    }
                    .and_then(|_| {
                        let nv12 = self.nv12.as_ref().unwrap();
                        let s0 = make_vp_stream(&nv12.input);
                        let s1 = make_vp_stream(self.camera_input.as_ref().unwrap());
                        let mut streams = [s0, s1];
                        let res = unsafe {
                            nv12.video_context
                                .VideoProcessorBlt(&nv12.processor, output, frame_number, &streams)
                        };
                        for s in &mut streams {
                            unsafe { ManuallyDrop::drop(&mut s.pInputSurface) };
                        }
                        res
                    })
                };

                if try_multi.is_ok() {
                    return Ok(());
                }
                // Driver rejected 2-stream composition; fall back to GPU texture copy for rest of session.
                self.supports_camera_composition = false;
                self.camera_input = None;
            }

            // Single-stream fallback: composite onto separate texture so canvas stays pristine.
            self.ensure_composite_texture()?;
            let comp = self.composite.as_ref().unwrap();
            unsafe {
                self.context.CopyResource(comp, &self.canvas);
                self.context.CopySubresourceRegion(
                    comp,
                    0,
                    bounds.x as u32,
                    bounds.y as u32,
                    0,
                    &overlay_tex,
                    0,
                    None,
                );
            }
            let nv12 = self.nv12.as_ref().context("NV12 pipeline not initialized")?;
            let comp_in = self.composite_input.as_ref().unwrap();
            return blt_single(nv12, comp_in, output, frame_number);
        }

        if let Some(comp) = &self.composite {
            // Keep the fallback input surface stable after camera loss.
            unsafe { self.context.CopyResource(comp, &self.canvas) };
            let nv12 = self.nv12.as_ref().context("NV12 pipeline not initialized")?;
            let comp_in = self.composite_input.as_ref().unwrap();
            return blt_single(nv12, comp_in, output, frame_number);
        }

        let nv12 = self.nv12.as_ref().context("NV12 pipeline not initialized")?;
        blt_single(nv12, &nv12.input, output, frame_number)
    }
}

fn make_vp_stream(view: &ID3D11VideoProcessorInputView) -> D3D11_VIDEO_PROCESSOR_STREAM {
    D3D11_VIDEO_PROCESSOR_STREAM {
        Enable: true.into(),
        pInputSurface: ManuallyDrop::new(Some(view.clone())),
        ..Default::default()
    }
}

fn blt_single(
    nv12: &Nv12Pipeline,
    input: &ID3D11VideoProcessorInputView,
    output: &ID3D11VideoProcessorOutputView,
    frame_number: u32,
) -> Result<()> {
    let mut streams = [make_vp_stream(input)];
    let res = unsafe {
        nv12.video_context
            .VideoProcessorBlt(&nv12.processor, output, frame_number, &streams)
    };
    unsafe { ManuallyDrop::drop(&mut streams[0].pInputSurface) };
    res.context("VideoProcessorBlt failed")
}

/// Converts raw `MF_SA_D3D11_BINDFLAGS` into a valid `u32` bind-flag mask including render target.
pub(crate) const fn nv12_pool_bind_flags(encoder_bind_flags: u32) -> u32 {
    encoder_bind_flags | (D3D11_BIND_RENDER_TARGET.0 as u32)
}
