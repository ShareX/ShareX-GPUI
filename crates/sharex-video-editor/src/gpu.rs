//! The graphics device the compositor draws with, and moving pictures to and from it.

use anyhow::{anyhow, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(crate) struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    lost: Arc<AtomicBool>,
    /// The buffer pictures are read back through, kept while the size stays.
    readback: Option<wgpu::Buffer>,
}

/// Work with the graphics driver on a thread of its own. The driver, and the layers loaded with it, clean up when ShareX
/// exits, and crash if a thread still uses them then. So the exit waits for the work under way, and no more begins.
/// Not to be taken twice by one thread.
pub(crate) struct Work(());

#[cfg(target_os = "linux")]
mod exit {
    use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    /// How much work is under way, and whether ShareX exits.
    static STATE: Mutex<(usize, bool)> = Mutex::new((0, false));
    static CHANGED: Condvar = Condvar::new();

    fn state() -> MutexGuard<'static, (usize, bool)> {
        STATE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin() {
        // While ShareX exits this waits for good: the thread ends with it.
        let mut state = CHANGED.wait_while(state(), |s| s.1).unwrap_or_else(PoisonError::into_inner);
        state.0 += 1;
    }

    pub fn end() {
        state().0 -= 1;
        CHANGED.notify_all();
    }

    extern "C" fn wait() {
        let mut state = state();
        // It is registered more than once, and waits only once.
        if std::mem::replace(&mut state.1, true) {
            return;
        }
        // A file that hangs doesn't keep ShareX from exiting for long.
        let _ = CHANGED.wait_timeout_while(state, Duration::from_secs(5), |s| s.0 > 0);
    }

    pub fn watch() {
        unsafe extern "C" {
            safe fn atexit(run: extern "C" fn()) -> std::ffi::c_int;
        }
        if atexit(wait) != 0 {
            log::warn!("the exit can't wait for the Video editor's graphics");
        }
    }
}

impl Work {
    pub fn begin() -> Self {
        #[cfg(target_os = "linux")]
        exit::begin();
        Self(())
    }

    /// To be called once a driver is loaded, and once it has drawn: what asks last to run at the exit runs first, and this
    /// has to run before the driver cleans up.
    pub fn watch_exit(&self) {
        #[cfg(target_os = "linux")]
        exit::watch();
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        exit::end();
    }
}

impl Gpu {
    /// The fastest graphics card, or a software one when there is none.
    pub fn new(work: &Work) -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = if cfg!(windows) {
            wgpu::Backends::DX12
        } else if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN | wgpu::Backends::GL
        };
        let instance = wgpu::Instance::new(descriptor);
        let adapter = |fallback| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: fallback,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
        };
        let adapter = adapter(false).or_else(|_| adapter(true)).map_err(|e| anyhow!("no graphics device: {e}"))?;
        work.watch_exit();
        let info = adapter.get_info();
        log::info!("the Video editor draws with {} ({:?})", info.name, info.backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("video editor"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()).using_alignment(adapter.limits()),
            // The default takes blocks of hundreds of megabytes ahead, which a few pictures at a time never fill.
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .context("the graphics device could not be opened")?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            log::warn!("the Video editor's graphics device was lost ({reason:?}): {message}");
            flag.store(true, Ordering::Relaxed);
        });
        device.on_uncaptured_error(Arc::new(|e| log::error!("the Video editor's compositor: {e}")));
        Ok(Self { device, queue, lost, readback: None })
    }

    /// The device went away (a driver update, a card unplugged): make another.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    pub fn texture(&self, format: wgpu::TextureFormat, width: u32, height: u32, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// Fills a texture from rows `stride` bytes apart.
    pub fn upload(&self, texture: &wgpu::Texture, data: &[u8], stride: u32) {
        self.queue.write_texture(
            texture.as_image_copy(),
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            texture.size(),
        );
    }

    /// Runs `encoder` and hands each texture's rows to `take`: the texture's number, its padded bytes, and the bytes from
    /// one row to the next.
    pub fn read(&mut self, mut encoder: wgpu::CommandEncoder, textures: &[&wgpu::Texture], mut take: impl FnMut(usize, &[u8], usize)) -> Result<()> {
        let mut size = 0;
        let parts: Vec<(u64, u32, u64)> = textures
            .iter()
            .map(|t| {
                let pixel = t.format().block_copy_size(None).unwrap_or(4);
                let stride = (t.width() * pixel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                let part = (size, stride, u64::from(stride) * u64::from(t.height()));
                size += part.2;
                part
            })
            .collect();
        if self.readback.as_ref().is_none_or(|b| b.size() != size) {
            self.readback = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.readback.as_ref().context("no readback buffer")?;
        for (texture, &(offset, stride, _)) in textures.iter().zip(&parts) {
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer, layout: wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(stride), rows_per_image: None } },
                texture.size(),
            );
        }
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("the graphics device stopped: {e}"))?;
        rx.recv().context("the graphics device stopped")?.map_err(|e| anyhow!("the picture could not be read back: {e}"))?;
        for (i, &(offset, stride, length)) in parts.iter().enumerate() {
            let view = buffer.get_mapped_range(offset..offset + length).map_err(|e| anyhow!("the picture could not be read back: {e}"))?;
            take(i, &view, stride as usize);
        }
        buffer.unmap();
        Ok(())
    }
}
