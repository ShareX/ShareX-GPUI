//! Wayland `xdg-desktop-portal` ScreenCast + PipeWire video capture backend (`ashpd` + `pipewire`).
//!
//! Works across GNOME, KDE Plasma, Hyprland, Sway, COSMIC, niri, and Flatpak sandboxes.
//! Negotiates MemFd/SHM buffers (so `nomodeset`/`llvmpipe` machines work without EGL) as well
//! as DMA-BUF linear mapping fallback, honors `include_cursor` (`EMBEDDED`/`HIDDEN`), supports
//! window streams and monitor region cropping, and handles live `resume(Some(new_region))`.

use crate::sys::linux::pixel::{FrameFormat, blit_scaled_to_bgra, convert_and_crop_to_bgra};
use crate::sys::linux::wayland_screencopy::output_place;
use crate::{PixelRect, RecordingTarget};
use anyhow::{Context, Result, bail};
use ashpd::desktop::PersistMode;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use pipewire::context::ContextRc;
use pipewire::keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE};
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::buffer::DataType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::param::{ParamType, format_utils};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{self, Pod};
use pipewire::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use pipewire::stream::{StreamFlags, StreamRc, StreamState};
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Decoded frame received from the PipeWire ScreenCast stream.
struct PortalFrame {
    width: u32,
    height: u32,
    stride: usize,
    format: FrameFormat,
    data: Vec<u8>,
}

struct SharedPortalFrame {
    latest: Mutex<Option<PortalFrame>>,
    cond: Condvar,
    disconnected: AtomicBool,
}

/// Active Wayland portal ScreenCast + PipeWire video stream capturer.
pub struct PortalScreenCastCapturer {
    shared: Arc<SharedPortalFrame>,
    /// Where the streamed output is on the desktop's pixel grid, which regions are on; at the stream's own position and
    /// size when the compositor doesn't tell.
    place: PixelRect,
    stream_size: (u32, u32),
    is_window_stream: bool,
    pw_quit: Option<pipewire::channel::Sender<()>>,
    pw_thread: Option<JoinHandle<()>>,
    portal_stop: Option<mpsc::Sender<()>>,
    portal_thread: Option<JoinHandle<()>>,
}

impl PortalScreenCastCapturer {
    /// Opens an `xdg-desktop-portal` ScreenCast session and connects a PipeWire video stream.
    pub fn open(target: RecordingTarget, include_cursor: bool, fps: u32) -> Result<Self> {
        let is_window_stream = matches!(target, RecordingTarget::Window(_));
        let (init_tx, init_rx) = mpsc::channel::<Result<PortalSessionInfo>>();
        let (portal_stop_tx, portal_stop_rx) = mpsc::channel::<()>();

        // Keep the D-Bus portal session alive on a dedicated thread until recording stops.
        let portal_thread = thread::Builder::new()
            .name("sharex-portal-session".into())
            .spawn(move || {
                futures_lite::future::block_on(async move {
                    let setup = async {
                        let proxy = Screencast::new()
                            .await
                            .context("connecting to org.freedesktop.portal.ScreenCast")?;
                        let session = proxy
                            .create_session(Default::default())
                            .await
                            .context("creating ScreenCast portal session")?;

                        let available_cursors = proxy
                            .available_cursor_modes()
                            .await
                            .unwrap_or(CursorMode::HIDDEN | CursorMode::EMBEDDED);
                        let desired_cursor = choose_portal_cursor_mode(include_cursor, available_cursors);

                        let sources = if is_window_stream {
                            SourceType::WINDOW
                        } else {
                            SourceType::MONITOR
                        };

                        let mut opts = SelectSourcesOptions::default()
                            .set_sources(sources)
                            .set_multiple(false)
                            .set_persist_mode(PersistMode::DoNot);
                        if let Some(mode) = desired_cursor {
                            opts = opts.set_cursor_mode(mode);
                        }

                        proxy
                            .select_sources(&session, opts)
                            .await
                            .context("selecting ScreenCast portal sources")?;

                        let response = proxy
                            .start(&session, None, Default::default())
                            .await
                            .context("starting ScreenCast portal session")?
                            .response()
                            .context("ScreenCast portal request cancelled or rejected")?;

                        let stream = response
                            .streams()
                            .first()
                            .context("ScreenCast portal returned no streams")?;

                        let node_id = stream.pipe_wire_node_id();
                        let position = stream.position().unwrap_or((0, 0));
                        let size = stream
                            .size()
                            .map(|(w, h)| (w.max(0) as u32, h.max(0) as u32))
                            .unwrap_or((0, 0));

                        let pw_fd = proxy
                            .open_pipe_wire_remote(&session, Default::default())
                            .await
                            .context("opening ScreenCast PipeWire remote fd")?;

                        Ok::<_, anyhow::Error>((
                            session,
                            PortalSessionInfo {
                                node_id,
                                position,
                                size,
                                pw_fd,
                            },
                        ))
                    }
                    .await;

                    match setup {
                        Ok((session, info)) => {
                            let _ = init_tx.send(Ok(info));
                            // Wait until capturer drops / stops, then close portal session cleanly.
                            let _ = portal_stop_rx.recv();
                            let _ = session.close().await;
                        }
                        Err(err) => {
                            let _ = init_tx.send(Err(err));
                        }
                    }
                });
            })
            .context("spawning ScreenCast portal session thread")?;

        let info = init_rx
            .recv()
            .context("ScreenCast portal session thread terminated unexpectedly")??;

        let shared = Arc::new(SharedPortalFrame {
            latest: Mutex::new(None),
            cond: Condvar::new(),
            disconnected: AtomicBool::new(false),
        });
        let shared_pw = Arc::clone(&shared);
        let (pw_quit, pw_quit_rx) = pipewire::channel::channel::<()>();
        let (pw_ready_tx, pw_ready_rx) = mpsc::channel::<Result<()>>();
        let node_id = info.node_id;
        let pw_fd = info.pw_fd;

        let pw_thread = thread::Builder::new()
            .name("sharex-pw-video".into())
            .spawn(move || {
                run_pipewire_video_loop(pw_fd, node_id, fps, shared_pw, pw_quit_rx, pw_ready_tx);
            })
            .context("spawning PipeWire video capture thread")?;

        match pw_ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                let _ = pw_quit.send(());
                let _ = pw_thread.join();
                let _ = portal_stop_tx.send(());
                let _ = portal_thread.join();
                return Err(err);
            }
            Err(_) => {
                let _ = pw_quit.send(());
                let _ = pw_thread.join();
                let _ = portal_stop_tx.send(());
                let _ = portal_thread.join();
                bail!("Timed out waiting for PipeWire ScreenCast video stream to negotiate.");
            }
        }

        // Wait briefly for the first video frame so initial dimensions are accurate even if the
        // portal omitted stream.size().
        let mut resolved_size = info.size;
        if resolved_size.0 == 0 || resolved_size.1 == 0 {
            let guard = shared.latest.lock().unwrap();
            let (guard, _) = shared
                .cond
                .wait_timeout_while(guard, Duration::from_secs(2), |f| {
                    f.is_none() && !shared.disconnected.load(Ordering::Acquire)
                })
                .unwrap();
            if let Some(frame) = guard.as_ref() {
                resolved_size = (frame.width, frame.height);
            }
        }

        let place = (!is_window_stream)
            .then(|| output_place(info.position))
            .flatten()
            .unwrap_or_else(|| PixelRect::new(info.position.0, info.position.1, resolved_size.0, resolved_size.1));

        Ok(Self {
            shared,
            place,
            stream_size: resolved_size,
            is_window_stream,
            pw_quit: Some(pw_quit),
            pw_thread: Some(pw_thread),
            portal_stop: Some(portal_stop_tx),
            portal_thread: Some(portal_thread),
        })
    }

    /// Whether the PipeWire stream has ended, for example because sharing was stopped.
    pub fn is_disconnected(&self) -> bool {
        self.shared.disconnected.load(Ordering::Acquire)
    }

    pub fn stream_dimensions(&self) -> (u32, u32) {
        if let Ok(guard) = self.shared.latest.lock()
            && let Some(frame) = guard.as_ref()
        {
            return (frame.width, frame.height);
        }
        self.stream_size
    }

    /// Reads the latest PipeWire frame and crops/converts it into tightly-packed BGRA8888.
    pub fn capture_frame(
        &self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        wait_timeout: Duration,
    ) -> Result<bool> {
        let mut guard = self.shared.latest.lock().unwrap();
        if guard.is_none() && !self.shared.disconnected.load(Ordering::Acquire) {
            let (g, _) = self
                .shared
                .cond
                .wait_timeout_while(guard, wait_timeout, |f| {
                    f.is_none() && !self.shared.disconnected.load(Ordering::Acquire)
                })
                .unwrap();
            guard = g;
        }

        if self.shared.disconnected.load(Ordering::Acquire) && guard.is_none() {
            bail!("PipeWire ScreenCast video stream disconnected.");
        }

        let Some(frame) = guard.as_ref() else {
            return Ok(false);
        };

        let (crop_x, crop_y) = if self.is_window_stream {
            (0, 0)
        } else {
            (region.x - self.place.x, region.y - self.place.y)
        };
        // An output below the largest scale has fewer pixels than its place on the desktop.
        if !self.is_window_stream && (frame.width, frame.height) != (self.place.width, self.place.height) && !self.place.is_empty() {
            dst_bgra.fill(0);
            blit_scaled_to_bgra(
                &frame.data,
                frame.width,
                frame.height,
                frame.stride,
                frame.format,
                false,
                self.place,
                PixelRect::new(region.x, region.y, dst_w, dst_h),
                dst_bgra,
            );
            return Ok(true);
        }

        convert_and_crop_to_bgra(
            &frame.data,
            frame.width,
            frame.height,
            frame.stride,
            frame.format,
            false,
            crop_x,
            crop_y,
            dst_w,
            dst_h,
            dst_bgra,
        );
        Ok(true)
    }
}

impl Drop for PortalScreenCastCapturer {
    fn drop(&mut self) {
        if let Some(tx) = self.pw_quit.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.pw_thread.take() {
            let _ = handle.join();
        }
        if let Some(tx) = self.portal_stop.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.portal_thread.take() {
            let _ = handle.join();
        }
    }
}

struct PortalSessionInfo {
    node_id: u32,
    position: (i32, i32),
    size: (u32, u32),
    pw_fd: OwnedFd,
}

/// Chooses the appropriate `xdg-desktop-portal` `CursorMode` given user preference and portal capabilities.
pub fn choose_portal_cursor_mode(include_cursor: bool, available: CursorMode) -> Option<CursorMode> {
    if include_cursor {
        if available.contains(CursorMode::EMBEDDED) {
            Some(CursorMode::EMBEDDED)
        } else if available.contains(CursorMode::METADATA) {
            Some(CursorMode::METADATA)
        } else {
            None
        }
    } else if available.contains(CursorMode::HIDDEN) {
        Some(CursorMode::HIDDEN)
    } else {
        None
    }
}

/// Maps a PipeWire SPA [`VideoFormat`] to our unified [`FrameFormat`].
pub fn pipewire_video_format_to_frame_format(fmt: VideoFormat) -> Option<FrameFormat> {
    match fmt {
        VideoFormat::BGRA => Some(FrameFormat::Bgra8),
        VideoFormat::BGRx => Some(FrameFormat::Bgrx8),
        VideoFormat::RGBA => Some(FrameFormat::Rgba8),
        VideoFormat::RGBx => Some(FrameFormat::Rgbx8),
        VideoFormat::ARGB => Some(FrameFormat::Argb8),
        VideoFormat::xRGB => Some(FrameFormat::Xrgb8),
        VideoFormat::ABGR => Some(FrameFormat::Abgr8),
        VideoFormat::xBGR => Some(FrameFormat::Xbgr8),
        VideoFormat::RGB => Some(FrameFormat::Rgb24),
        VideoFormat::BGR => Some(FrameFormat::Bgr24),
        _ => None,
    }
}

struct PwVideoUserData {
    format: VideoInfoRaw,
}

fn run_pipewire_video_loop(
    pw_fd: OwnedFd,
    node_id: u32,
    fps: u32,
    shared: Arc<SharedPortalFrame>,
    quit_rx: pipewire::channel::Receiver<()>,
    ready_tx: mpsc::Sender<Result<()>>,
) {
    pipewire::init();
    let ready_tx = Arc::new(Mutex::new(Some(ready_tx)));
    let send_ready = |res: Result<()>| {
        if let Ok(mut guard) = ready_tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(res);
        }
    };

    let Ok(main_loop) = MainLoopRc::new(None) else {
        send_ready(Err(anyhow::anyhow!("Failed to initialize PipeWire MainLoop")));
        return;
    };
    let Ok(context) = ContextRc::new(&main_loop, None) else {
        send_ready(Err(anyhow::anyhow!("Failed to initialize PipeWire Context")));
        return;
    };
    let Ok(core) = context.connect_fd_rc(pw_fd, None) else {
        send_ready(Err(anyhow::anyhow!("Failed to connect PipeWire remote fd")));
        return;
    };

    let Ok(stream) = StreamRc::new(
        core,
        "ShareX Screen Recorder",
        properties! {
            *MEDIA_TYPE => "Video",
            *MEDIA_CATEGORY => "Capture",
            *MEDIA_ROLE => "Screen",
        },
    ) else {
        send_ready(Err(anyhow::anyhow!("Failed to create PipeWire video stream")));
        return;
    };

    let shared_state = Arc::clone(&shared);
    let shared_proc = Arc::clone(&shared);
    let ready_state = Arc::clone(&ready_tx);
    let loop_err = main_loop.clone();

    let listener_res = stream
        .add_local_listener_with_user_data(PwVideoUserData {
            format: VideoInfoRaw::default(),
        })
        .state_changed(move |_, _, _old, new| match new {
            StreamState::Streaming => {
                if let Ok(mut guard) = ready_state.lock()
                    && let Some(tx) = guard.take()
                {
                    let _ = tx.send(Ok(()));
                }
            }
            StreamState::Error(msg) => {
                shared_state.disconnected.store(true, Ordering::Release);
                shared_state.cond.notify_all();
                if let Ok(mut guard) = ready_state.lock()
                    && let Some(tx) = guard.take()
                {
                    let _ = tx.send(Err(anyhow::anyhow!("PipeWire video stream error: {msg}")));
                }
                loop_err.quit();
            }
            StreamState::Unconnected => {
                shared_state.disconnected.store(true, Ordering::Release);
                shared_state.cond.notify_all();
            }
            _ => {}
        })
        .param_changed(|stream, user_data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = format_utils::parse_format(param) else {
                return;
            };
            if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
                return;
            }
            if user_data.format.parse(param).is_err() {
                return;
            }

            // Explicitly advertise MemFd + MemPtr + DmaBuf support so software-rendered
            // (`nomodeset`/`llvmpipe`) desktops negotiate MemFd/SHM buffers without EGL.
            let buffer_types: i32 = (1 << DataType::MemFd.as_raw())
                | (1 << DataType::MemPtr.as_raw())
                | (1 << DataType::DmaBuf.as_raw());
            let buf_obj = pod::Object {
                type_: SpaTypes::ObjectParamBuffers.as_raw(),
                id: ParamType::Buffers.as_raw(),
                properties: vec![pod::Property {
                    key: pipewire::spa::sys::SPA_PARAM_BUFFERS_dataType,
                    flags: pod::PropertyFlags::empty(),
                    value: pod::Value::Int(buffer_types),
                }],
            };
            if let Ok((bytes, _)) =
                PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(buf_obj))
            {
                let buf = bytes.into_inner();
                if let Some(pod) = Pod::from_bytes(&buf) {
                    let mut params = [pod];
                    let _ = stream.update_params(&mut params);
                }
            }
        })
        .process(move |stream, user_data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            if datas.is_empty() {
                return;
            }
            let size = user_data.format.size();
            if size.width == 0 || size.height == 0 {
                return;
            }
            let Some(frame_fmt) = pipewire_video_format_to_frame_format(user_data.format.format())
            else {
                return;
            };
            let data0 = &mut datas[0];
            let data_type = data0.type_();
            let chunk = data0.chunk();
            let offset = chunk.offset() as usize;
            let chunk_size = chunk.size() as usize;
            let raw_stride = chunk.stride();
            let stride = if raw_stride > 0 {
                raw_stride as usize
            } else {
                (size.width as usize) * frame_fmt.bytes_per_pixel()
            };

            let copied: Option<Vec<u8>> = if let Some(slice) = data0.data() {
                let end = if chunk_size > 0 {
                    offset.saturating_add(chunk_size).min(slice.len())
                } else {
                    slice.len()
                };
                if offset < end {
                    Some(slice[offset..end].to_vec())
                } else {
                    None
                }
            } else if data_type == DataType::DmaBuf {
                // Linear DMA-BUF mmap fallback when compositor delivers a DMA-BUF without MAP_BUFFERS.
                let raw = data0.as_raw();
                let fd = raw.fd as libc::c_int;
                let map_len = (raw.maxsize as usize).max(stride * size.height as usize);
                if fd >= 0 && map_len > 0 {
                    let ptr = unsafe {
                        libc::mmap(
                            std::ptr::null_mut(),
                            map_len,
                            libc::PROT_READ,
                            libc::MAP_SHARED,
                            fd,
                            raw.mapoffset as libc::off_t,
                        )
                    };
                    if ptr != libc::MAP_FAILED {
                        let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), map_len) };
                        let end = if chunk_size > 0 {
                            offset.saturating_add(chunk_size).min(bytes.len())
                        } else {
                            bytes.len()
                        };
                        let out = if offset < end {
                            Some(bytes[offset..end].to_vec())
                        } else {
                            None
                        };
                        unsafe {
                            libc::munmap(ptr, map_len);
                        }
                        out
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(frame_bytes) = copied
                && let Ok(mut guard) = shared_proc.latest.lock()
            {
                *guard = Some(PortalFrame {
                    width: size.width,
                    height: size.height,
                    stride,
                    format: frame_fmt,
                    data: frame_bytes,
                });
                shared_proc.cond.notify_all();
            }
        })
        .register();

    let Ok(_listener) = listener_res else {
        send_ready(Err(anyhow::anyhow!("Failed to register PipeWire video stream listener")));
        return;
    };

    let obj = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
            VideoFormat::xRGB,
            VideoFormat::ARGB,
            VideoFormat::RGB,
            VideoFormat::BGR,
        ),
        pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction {
                num: fps.max(1),
                denom: 1
            },
            Fraction { num: 0, denom: 1 },
            Fraction {
                num: 240,
                denom: 1
            }
        ),
    );

    let Ok((values, _)) =
        PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(obj))
    else {
        send_ready(Err(anyhow::anyhow!("Failed to serialize PipeWire video format pod")));
        return;
    };
    let values = values.into_inner();
    let Some(pod) = Pod::from_bytes(&values) else {
        send_ready(Err(anyhow::anyhow!("Invalid PipeWire video format pod")));
        return;
    };

    let mut params = [pod];
    if let Err(err) = stream.connect(
        Direction::Input,
        Some(node_id),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut params,
    ) {
        send_ready(Err(anyhow::anyhow!("PipeWire video stream connect failed: {err}")));
        return;
    }

    let loop_quit = main_loop.clone();
    let _quit_watch = quit_rx.attach(main_loop.loop_(), move |_| {
        loop_quit.quit();
    });

    main_loop.run();

    shared.disconnected.store(true, Ordering::Release);
    shared.cond.notify_all();
    let _ = stream.disconnect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_portal_cursor_mode_respecting_available_flags() {
        let all = CursorMode::HIDDEN | CursorMode::EMBEDDED | CursorMode::METADATA;
        assert_eq!(choose_portal_cursor_mode(true, all), Some(CursorMode::EMBEDDED));
        assert_eq!(choose_portal_cursor_mode(false, all), Some(CursorMode::HIDDEN));

        let meta_only = CursorMode::METADATA;
        assert_eq!(choose_portal_cursor_mode(true, meta_only), Some(CursorMode::METADATA));
        assert_eq!(choose_portal_cursor_mode(false, meta_only), None);
    }

    #[test]
    fn maps_pipewire_video_formats_to_frame_formats() {
        assert_eq!(pipewire_video_format_to_frame_format(VideoFormat::BGRx), Some(FrameFormat::Bgrx8));
        assert_eq!(pipewire_video_format_to_frame_format(VideoFormat::BGRA), Some(FrameFormat::Bgra8));
        assert_eq!(pipewire_video_format_to_frame_format(VideoFormat::RGBA), Some(FrameFormat::Rgba8));
        assert_eq!(pipewire_video_format_to_frame_format(VideoFormat::RGB), Some(FrameFormat::Rgb24));
        assert_eq!(pipewire_video_format_to_frame_format(VideoFormat::NV12), None);
    }
}
