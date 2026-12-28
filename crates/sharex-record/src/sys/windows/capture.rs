//! Windows.Graphics.Capture single-HWND and multi-HMONITOR GPU-stitched capture session.

use super::devices::qpc_hns_to_clock_ns;
use super::graphics::{GpuVideoProcessor, GraphicsDevice, HdrToneMapShader, query_monitor_color_info};
use super::layout::{
    HNS_PER_SECOND, MonitorColorInfo, MonitorRect, compute_monitor_tiles, effective_output_size,
};
use crate::{PixelRect, RecordingOptions, RecordingTarget};
use anyhow::{Context, Result, bail};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
    GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{E_NOINTERFACE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows_core::{BOOL, IInspectable, Interface, factory};

/// One Windows.Graphics.Capture target (either a single window or one intersecting display).
pub(crate) struct CaptureTarget {
    pub(crate) item: GraphicsCaptureItem,
    pub(crate) source: PixelRect,
    pub(crate) dest_x: u32,
    pub(crate) dest_y: u32,
    pub(crate) monitor: HMONITOR,
    pub(crate) window: Option<HWND>,
}

/// Resolves WGC capture targets for a window handle or desktop region.
pub(crate) fn get_capture_targets(
    options: &RecordingOptions,
) -> Result<(Vec<CaptureTarget>, u32, u32)> {
    let supported = GraphicsCaptureSession::IsSupported()
        .context("checking Windows.Graphics.Capture support")?;
    if !supported {
        bail!("Windows Graphics Capture is unavailable in this Windows session.");
    }

    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .context("obtaining IGraphicsCaptureItemInterop activation factory")?;

    match options.target {
        RecordingTarget::Window(handle) => {
            let hwnd = HWND(handle as usize as *mut c_void);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                bail!("The capture window no longer exists.");
            }
            let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }
                .context("CreateForWindow failed for target HWND")?;
            let size = item.Size().context("reading GraphicsCaptureItem::Size")?;
            let raw_w = size.Width.max(0) as u32;
            let raw_h = size.Height.max(0) as u32;
            let (width, height) = effective_output_size(raw_w, raw_h, options.is_gif())?;
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            Ok((
                vec![CaptureTarget {
                    item,
                    source: PixelRect::new(0, 0, width, height),
                    dest_x: 0,
                    dest_y: 0,
                    monitor,
                    window: Some(hwnd),
                }],
                width,
                height,
            ))
        }
        RecordingTarget::Region(region) => {
            let monitors = enumerate_monitors()?;
            let (tiles, width, height) =
                compute_monitor_tiles(region, options.is_gif(), &monitors)?;
            let mut targets = Vec::with_capacity(tiles.len());
            for tile in tiles {
                let hmon = HMONITOR(tile.monitor as *mut c_void);
                let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(hmon) }
                    .context("CreateForMonitor failed for display")?;
                targets.push(CaptureTarget {
                    item,
                    source: tile.source,
                    dest_x: tile.dest_x,
                    dest_y: tile.dest_y,
                    monitor: hmon,
                    window: None,
                });
            }
            Ok((targets, width, height))
        }
    }
}

/// The monitor handle matching `target`'s capture adapter, or the primary monitor as fallback.
pub(crate) fn probe_monitor_handle(target: RecordingTarget) -> HMONITOR {
    if let RecordingTarget::Window(handle) = target {
        let hwnd = HWND(handle as usize as *mut c_void);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        }
    }
    let monitors = enumerate_monitors().unwrap_or_default();
    super::layout::select_probe_monitor(target, &monitors)
        .map(|h| HMONITOR(h as *mut c_void))
        .unwrap_or_default()
}

/// The desktop's monitors in desktop pixels, and whether each is the primary one (the one at the origin).
pub(crate) fn desktop_screens() -> Vec<(PixelRect, bool)> {
    enumerate_monitors().unwrap_or_default().into_iter().map(|m| (m.bounds, m.bounds.x == 0 && m.bounds.y == 0)).collect()
}

fn enumerate_monitors() -> Result<Vec<MonitorRect>> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _hdc: HDC,
        bounds: *mut RECT,
        state: LPARAM,
    ) -> BOOL {
        if bounds.is_null() {
            return true.into();
        }
        let rect = unsafe { *bounds };
        let list = unsafe { &mut *(state.0 as *mut Vec<MonitorRect>) };
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        list.push(MonitorRect {
            handle: monitor.0 as isize,
            bounds: PixelRect::new(rect.left, rect.top, w, h),
        });
        true.into()
    }

    let mut monitors: Vec<MonitorRect> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&mut monitors as *mut Vec<MonitorRect>) as isize),
        )
    };
    if !ok.as_bool() {
        bail!("EnumDisplayMonitors failed.");
    }
    Ok(monitors)
}

struct CaptureSource {
    target: CaptureTarget,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    initial_width: i32,
    initial_height: i32,
    color: MonitorColorInfo,
    hdr_frame: Option<ID3D11Texture2D>,
    hdr_view: Option<ID3D11ShaderResourceView>,
    closed_token: Option<i64>,
    closed: Arc<AtomicBool>,
    has_frame: bool,
}

impl Drop for CaptureSource {
    fn drop(&mut self) {
        if let Some(token) = self.closed_token.take() {
            let _ = self.target.item.RemoveClosed(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Manages one or more WGC frame pools/sessions and copies/tone-maps them onto [`GpuVideoProcessor::canvas`].
pub(crate) struct GraphicsCapture {
    sources: Vec<CaptureSource>,
    tone_mapper: Option<HdrToneMapShader>,
    include_cursor: bool,
    borderless: bool,
    hdr_tone_mapping: bool,
    fps: u32,
    latest_timestamp_ns: i64,
}

impl GraphicsCapture {
    pub(crate) fn new(
        graphics: &GraphicsDevice,
        targets: Vec<CaptureTarget>,
        include_cursor: bool,
        fps: u32,
        hdr_tone_mapping: bool,
    ) -> Result<Self> {
        let borderless = request_borderless_access();
        let mut capture = Self {
            sources: Vec::new(),
            tone_mapper: None,
            include_cursor,
            borderless,
            hdr_tone_mapping,
            fps,
            latest_timestamp_ns: 0,
        };
        capture.create_sources(graphics, targets)?;
        Ok(capture)
    }

    fn create_sources(
        &mut self,
        graphics: &GraphicsDevice,
        targets: Vec<CaptureTarget>,
    ) -> Result<()> {
        for target in targets {
            let item_size = target
                .item
                .Size()
                .context("reading GraphicsCaptureItem::Size")?;
            let color = if self.hdr_tone_mapping {
                query_monitor_color_info(target.monitor)
            } else {
                MonitorColorInfo::SDR
            };
            let pixel_format = if color.is_hdr {
                DirectXPixelFormat::R16G16B16A16Float
            } else {
                DirectXPixelFormat::B8G8R8A8UIntNormalized
            };
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &graphics.winrt_device,
                pixel_format,
                2,
                item_size,
            )
            .context("Direct3D11CaptureFramePool::CreateFreeThreaded failed")?;
            let session = pool
                .CreateCaptureSession(&target.item)
                .context("Direct3D11CaptureFramePool::CreateCaptureSession failed")?;

            // Optional Windows 11 24H2 capture pacing (ignore E_NOINTERFACE on older Windows).
            let interval = TimeSpan {
                duration: HNS_PER_SECOND / self.fps.max(1) as i64,
            };
            if let Err(err) = session.SetMinUpdateInterval(interval)
                && err.code() != E_NOINTERFACE
            {
                log::debug!("SetMinUpdateInterval unavailable: {err}");
            }

            let _ = session.SetIsCursorCaptureEnabled(self.include_cursor);
            if self.borderless {
                let _ = session.SetIsBorderRequired(false);
            }

            let closed = Arc::new(AtomicBool::new(false));
            let closed_flag = Arc::clone(&closed);
            let handler = TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(
                move |_, _| {
                    closed_flag.store(true, Ordering::Release);
                    Ok(())
                },
            );
            let closed_token = target.item.Closed(&handler).ok();

            let (hdr_frame, hdr_view) = if color.is_hdr {
                if self.tone_mapper.is_none() {
                    self.tone_mapper = Some(HdrToneMapShader::new(graphics)?);
                }
                let frame = graphics.create_texture(
                    target.source.width,
                    target.source.height,
                    DXGI_FORMAT_R16G16B16A16_FLOAT,
                    D3D11_BIND_SHADER_RESOURCE.0 as u32,
                )?;
                let mut view = None;
                unsafe {
                    graphics
                        .device
                        .CreateShaderResourceView(&frame, None, Some(&mut view))
                }
                .context("creating HDR frame SRV")?;
                (Some(frame), view)
            } else {
                (None, None)
            };

            self.sources.push(CaptureSource {
                target,
                pool,
                session,
                initial_width: item_size.Width,
                initial_height: item_size.Height,
                color,
                hdr_frame,
                hdr_view,
                closed_token,
                closed,
                has_frame: false,
            });
        }
        Ok(())
    }

    pub(crate) fn start(&self) -> Result<()> {
        for src in &self.sources {
            src.session
                .StartCapture()
                .context("GraphicsCaptureSession::StartCapture failed")?;
        }
        Ok(())
    }

    /// Replaces the WGC sources while paused, keeping the D3D11 device, encoder, audio, and camera alive.
    pub(crate) fn retarget(
        &mut self,
        graphics: &GraphicsDevice,
        processor: &GpuVideoProcessor,
        targets: Vec<CaptureTarget>,
    ) -> Result<()> {
        self.sources.clear();
        processor.clear();
        self.latest_timestamp_ns = 0;
        if let Err(err) = self.create_sources(graphics, targets).and_then(|()| self.start()) {
            self.sources.clear();
            return Err(err);
        }
        Ok(())
    }

    pub(crate) fn has_frame(&self) -> bool {
        !self.sources.is_empty() && self.sources.iter().all(|s| s.has_frame)
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.sources
            .iter()
            .any(|s| s.closed.load(Ordering::Acquire))
    }

    pub(crate) fn latest_timestamp_ns(&self) -> i64 {
        self.latest_timestamp_ns
    }

    /// Drains up to 2 pending frames per WGC source and composites the latest frame onto the GPU canvas.
    pub(crate) fn update(
        &mut self,
        graphics: &GraphicsDevice,
        processor: &GpuVideoProcessor,
    ) -> Result<()> {
        let single_origin = self.sources.len() == 1
            && self.sources[0].target.source.x == 0
            && self.sources[0].target.source.y == 0;

        for src in &mut self.sources {
            if src.closed.load(Ordering::Acquire) {
                continue;
            }
            if let Some(hwnd) = src.target.window
                && !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            {
                src.closed.store(true, Ordering::Release);
                continue;
            }

            let mut latest: Option<Direct3D11CaptureFrame> = None;
            for _ in 0..2 {
                match src.pool.TryGetNextFrame() {
                    Ok(frame) => {
                        if let Some(prev) = latest.replace(frame) {
                            let _ = prev.Close();
                        }
                    }
                    Err(_) => break,
                }
            }
            let Some(frame) = latest else {
                continue;
            };

            let result = (|| -> Result<()> {
                let content_size = frame.ContentSize()?;
                if content_size.Width != src.initial_width
                    || content_size.Height != src.initial_height
                {
                    src.closed.store(true, Ordering::Release);
                    return Ok(());
                }

                let crop = src.target.source;
                let avail_w = (content_size.Width - crop.x).max(0) as u32;
                let avail_h = (content_size.Height - crop.y).max(0) as u32;
                let copy_w = crop.width.min(avail_w);
                let copy_h = crop.height.min(avail_h);
                if copy_w == 0 || copy_h == 0 {
                    return Ok(());
                }

                let surface = frame.Surface()?;
                let access: IDirect3DDxgiInterfaceAccess = surface
                    .cast()
                    .context("querying IDirect3DDxgiInterfaceAccess on WGC surface")?;
                let texture: ID3D11Texture2D = unsafe { access.GetInterface() }
                    .context("extracting ID3D11Texture2D from WGC frame")?;

                if single_origin {
                    processor.clear();
                }

                let src_box = D3D11_BOX {
                    left: crop.x as u32,
                    top: crop.y as u32,
                    front: 0,
                    right: (crop.x as u32) + copy_w,
                    bottom: (crop.y as u32) + copy_h,
                    back: 1,
                };

                if let (Some(hdr_frame), Some(hdr_view), Some(tone_mapper)) =
                    (&src.hdr_frame, &src.hdr_view, &self.tone_mapper)
                {
                    unsafe {
                        graphics.context.CopySubresourceRegion(
                            hdr_frame,
                            0,
                            0,
                            0,
                            0,
                            &texture,
                            0,
                            Some(&src_box),
                        );
                    }
                    tone_mapper.draw(
                        &processor.canvas_view,
                        hdr_view,
                        PixelRect::new(
                            src.target.dest_x as i32,
                            src.target.dest_y as i32,
                            copy_w,
                            copy_h,
                        ),
                        src.color,
                    );
                } else {
                    unsafe {
                        graphics.context.CopySubresourceRegion(
                            &processor.canvas,
                            0,
                            src.target.dest_x,
                            src.target.dest_y,
                            0,
                            &texture,
                            0,
                            Some(&src_box),
                        );
                    }
                }

                src.has_frame = true;
                let rel_time = frame.SystemRelativeTime()?.duration;
                let ts_ns = qpc_hns_to_clock_ns(rel_time);
                if ts_ns > self.latest_timestamp_ns {
                    self.latest_timestamp_ns = ts_ns;
                }
                Ok(())
            })();

            let _ = frame.Close();
            result?;
        }
        Ok(())
    }
}

fn request_borderless_access() -> bool {
    let Ok(op) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
    else {
        return false;
    };
    matches!(op.join(), Ok(AppCapabilityAccessStatus::Allowed))
}
