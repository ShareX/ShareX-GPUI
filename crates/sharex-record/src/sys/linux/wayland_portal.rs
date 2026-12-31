//! Wayland `xdg-desktop-portal` ScreenCast + PipeWire video capture backend (`ashpd` + `pipewire`).
//!
//! Works across GNOME, KDE Plasma, Hyprland, Sway, COSMIC, niri, and Flatpak sandboxes.
//! Negotiates MemFd/SHM buffers (so `nomodeset`/`llvmpipe` machines work without EGL) as well
//! as DMA-BUF linear mapping fallback, honors `include_cursor` (`EMBEDDED`/`HIDDEN`), supports
//! window streams and monitor region cropping, and handles live `resume(Some(new_region))`.

use crate::sys::linux::StreamReady;
use crate::sys::linux::pixel::{FrameFormat, blit_scaled_to_bgra, convert_and_crop_to_bgra, fill_opaque_black};
use crate::sys::linux::portal_tokens::{
    ErrorAction, StartDecision, TargetMonitor, TokenStore, TokenUpdate, decide_after_error,
    decide_after_start, plan_attempt, stream_matches_monitor,
};
use crate::sys::linux::wayland_screencopy::{output_place, target_monitor_for_region};
use crate::{PixelRect, RecordingTarget};
use anyhow::{Context, Result, anyhow, bail};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::ResponseError;
use ashpd::PortalError;
use pipewire::context::ContextRc;
use pipewire::keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE};
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::buffer::{ChunkFlags, DataType};
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::param::{ParamType, format_utils};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{self, Pod};
use pipewire::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use pipewire::stream::{StreamFlags, StreamRc, StreamState};
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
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

impl PortalFrame {
    fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            stride: 0,
            format: FrameFormat::Bgra8,
            data: Vec::new(),
        }
    }
}

struct PortalFrameBuffer {
    latest: Option<PortalFrame>,
    /// One recycled buffer returned by the consumer so the PipeWire callback avoids allocating per frame.
    spare: Option<PortalFrame>,
}

impl PortalFrameBuffer {
    /// Takes only the recycled spare (or allocates an empty buffer), leaving `latest` intact until copy succeeds.
    fn take_copy_buffer(&mut self) -> PortalFrame {
        self.spare.take().unwrap_or_else(PortalFrame::empty)
    }

    /// Publishes `frame` as `latest` on success (recycling the previous `latest`), or returns it to `spare` on failure.
    fn finish_copy(&mut self, frame: PortalFrame, ok: bool) -> bool {
        if ok {
            if let Some(prev) = self.latest.replace(frame) {
                self.spare = Some(prev);
            }
            true
        } else {
            if self.spare.is_none() {
                self.spare = Some(frame);
            }
            false
        }
    }
}

struct SharedPortalFrame {
    frames: Mutex<PortalFrameBuffer>,
    cond: Condvar,
    disconnected: AtomicBool,
}

/// Active Wayland portal ScreenCast + PipeWire video stream capturer.
pub struct PortalScreenCastCapturer {
    shared: Arc<SharedPortalFrame>,
    /// Most recently taken frame, owned by the consumer so conversion runs without holding the shared mutex
    /// and still preserves the last frame when no new frame arrived this tick.
    last_frame: Option<PortalFrame>,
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
    /// Restore tokens are read from and saved to `token_store`; with `None` the permission is not remembered.
    pub fn open(
        target: RecordingTarget,
        include_cursor: bool,
        fps: u32,
        token_store: Option<PathBuf>,
    ) -> Result<Self> {
        let is_window_stream = matches!(target, RecordingTarget::Window(_));
        let target_monitor: Option<TargetMonitor> = match target {
            RecordingTarget::Region(region) => target_monitor_for_region(region),
            RecordingTarget::Window(_) => None,
        };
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
                        let portal_version = proxy.version();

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

                        let store_path = token_store.filter(|_| !is_window_stream);
                        let mut store = store_path
                            .as_deref()
                            .map(TokenStore::load)
                            .unwrap_or_default();
                        let target_key = target_monitor.as_ref().map(|m| m.key.as_str());

                        for attempt in 0..2 {
                            let allow_token = attempt == 0;
                            let saved_token = target_key.and_then(|k| store.get(k));
                            let plan = plan_attempt(
                                portal_version,
                                is_window_stream,
                                target_key,
                                saved_token,
                                allow_token,
                                store_path.is_some(),
                            );

                            let session = proxy
                                .create_session(Default::default())
                                .await
                                .context("creating ScreenCast portal session")?;

                            let mut opts = SelectSourcesOptions::default()
                                .set_sources(sources)
                                .set_multiple(false)
                                .set_persist_mode(plan.persist_mode);
                            if let Some(token) = plan.restore_token.as_deref() {
                                opts = opts.set_restore_token(token);
                            }
                            if let Some(mode) = desired_cursor {
                                opts = opts.set_cursor_mode(mode);
                            }

                            if let Err(err) = proxy
                                .select_sources(&session, opts)
                                .await
                                .and_then(|req| req.response())
                            {
                                let _ = session.close().await;
                                if decide_after_error(plan.used_token(), is_portal_cancel(&err))
                                    == ErrorAction::DropTokenAndRetry
                                {
                                    remove_and_save_token(&mut store, store_path.as_deref(), target_key);
                                    log::info!("Saved ScreenCast restore token could not be reused; asking again");
                                    continue;
                                }
                                return Err(anyhow!(err)).context("selecting ScreenCast portal sources");
                            }

                            let request = match proxy.start(&session, None, Default::default()).await {
                                Ok(req) => req,
                                Err(err) => {
                                    let _ = session.close().await;
                                    if decide_after_error(plan.used_token(), is_portal_cancel(&err))
                                        == ErrorAction::DropTokenAndRetry
                                    {
                                        remove_and_save_token(&mut store, store_path.as_deref(), target_key);
                                        log::info!("Saved ScreenCast restore token could not be reused; asking again");
                                        continue;
                                    }
                                    return Err(anyhow!(err)).context("starting ScreenCast portal session");
                                }
                            };

                            let response = match request.response() {
                                Ok(resp) => resp,
                                Err(err) => {
                                    let _ = session.close().await;
                                    if decide_after_error(plan.used_token(), is_portal_cancel(&err))
                                        == ErrorAction::DropTokenAndRetry
                                    {
                                        remove_and_save_token(&mut store, store_path.as_deref(), target_key);
                                        log::info!("Saved ScreenCast restore token was rejected or expired; asking again");
                                        continue;
                                    }
                                    return Err(anyhow!(err))
                                        .context("ScreenCast portal request cancelled or rejected");
                                }
                            };

                            let Some(stream) = response.streams().first() else {
                                let _ = session.close().await;
                                if plan.used_token() {
                                    remove_and_save_token(&mut store, store_path.as_deref(), target_key);
                                    log::info!("Saved ScreenCast restore token returned no streams; asking again");
                                    continue;
                                }
                                bail!("ScreenCast portal returned no streams");
                            };

                            let matches_target = target_monitor.as_ref().is_some_and(|m| {
                                stream_matches_monitor(stream.position(), stream.size(), stream.mapping_id(), m)
                            });

                            match decide_after_start(
                                plan.should_persist(),
                                plan.used_token(),
                                matches_target,
                                response.restore_token(),
                            ) {
                                StartDecision::DropTokenAndRetry => {
                                    remove_and_save_token(&mut store, store_path.as_deref(), target_key);
                                    let _ = session.close().await;
                                    log::info!("Restored ScreenCast stream did not match the requested monitor; asking again");
                                    continue;
                                }
                                StartDecision::Accept { token_update } => {
                                    if let Some(key) = target_key {
                                        match token_update {
                                            TokenUpdate::Save(new_token) => {
                                                store.set(key.to_string(), new_token);
                                                save_token_store(&store, store_path.as_deref());
                                            }
                                            TokenUpdate::Remove => {
                                                remove_and_save_token(&mut store, store_path.as_deref(), Some(key));
                                            }
                                            TokenUpdate::Leave => {}
                                        }
                                    }
                                }
                            }

                            let node_id = stream.pipe_wire_node_id();
                            // Not every portal gives the output's position, and Hyprland's always says (0, 0).
                            let position = target_monitor
                                .as_ref()
                                .filter(|_| matches_target)
                                .map(|m| (m.logical_x, m.logical_y))
                                .or(stream.position())
                                .unwrap_or((0, 0));
                            let size = stream
                                .size()
                                .map(|(w, h)| (w.max(0) as u32, h.max(0) as u32))
                                .unwrap_or((0, 0));

                            let pw_fd = proxy
                                .open_pipe_wire_remote(&session, Default::default())
                                .await
                                .context("opening ScreenCast PipeWire remote fd")?;

                            return Ok::<_, anyhow::Error>((
                                session,
                                PortalSessionInfo {
                                    node_id,
                                    position,
                                    size,
                                    pw_fd,
                                },
                            ));
                        }

                        bail!("ScreenCast portal did not provide a valid stream")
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
            frames: Mutex::new(PortalFrameBuffer {
                latest: None,
                spare: None,
            }),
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
                let ready = StreamReady::new(pw_ready_tx);
                if let Err(err) = run_pipewire_video_loop(pw_fd, node_id, fps, shared_pw, pw_quit_rx, &ready) {
                    ready.answer(Err(err));
                }
            })
            .context("spawning PipeWire video capture thread")?;

        // From here on its `Drop` ends the threads, also when the stream doesn't start.
        let mut capturer = Self {
            shared,
            last_frame: None,
            place: PixelRect::default(),
            stream_size: info.size,
            is_window_stream,
            pw_quit: Some(pw_quit),
            pw_thread: Some(pw_thread),
            portal_stop: Some(portal_stop_tx),
            portal_thread: Some(portal_thread),
        };
        match pw_ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(started) => started?,
            Err(_) => bail!("Timed out waiting for PipeWire ScreenCast video stream to negotiate."),
        }

        // Wait briefly for the first video frame so initial dimensions are accurate even if the
        // portal omitted stream.size().
        if info.size.0 == 0 || info.size.1 == 0 {
            let shared = &capturer.shared;
            let guard = shared.frames.lock().unwrap();
            let (guard, _) = shared
                .cond
                .wait_timeout_while(guard, Duration::from_secs(2), |f| {
                    f.latest.is_none() && !shared.disconnected.load(Ordering::Acquire)
                })
                .unwrap();
            if let Some(frame) = guard.latest.as_ref() {
                capturer.stream_size = (frame.width, frame.height);
            }
        }

        capturer.place = (!is_window_stream)
            .then(|| output_place(info.position))
            .flatten()
            .unwrap_or_else(|| PixelRect::new(info.position.0, info.position.1, capturer.stream_size.0, capturer.stream_size.1));
        Ok(capturer)
    }

    /// Whether the PipeWire stream has ended, for example because sharing was stopped.
    pub fn is_disconnected(&self) -> bool {
        self.shared.disconnected.load(Ordering::Acquire)
    }

    pub fn stream_dimensions(&self) -> (u32, u32) {
        if let Ok(guard) = self.shared.frames.lock()
            && let Some(frame) = guard.latest.as_ref()
        {
            return (frame.width, frame.height);
        }
        if let Some(frame) = self.last_frame.as_ref() {
            return (frame.width, frame.height);
        }
        self.stream_size
    }

    /// Reads the latest PipeWire frame and crops/converts it into tightly-packed BGRA8888.
    /// Releases the shared frame mutex before crop/scale so PipeWire callbacks are never blocked.
    pub fn capture_frame(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        wait_timeout: Duration,
    ) -> Result<bool> {
        {
            let mut guard = self.shared.frames.lock().unwrap();
            if guard.latest.is_none()
                && self.last_frame.is_none()
                && !self.shared.disconnected.load(Ordering::Acquire)
            {
                let (g, _) = self
                    .shared
                    .cond
                    .wait_timeout_while(guard, wait_timeout, |f| {
                        f.latest.is_none() && !self.shared.disconnected.load(Ordering::Acquire)
                    })
                    .unwrap();
                guard = g;
            }

            if self.shared.disconnected.load(Ordering::Acquire)
                && guard.latest.is_none()
                && self.last_frame.is_none()
            {
                bail!("PipeWire ScreenCast video stream disconnected.");
            }

            if let Some(new_frame) = guard.latest.take() {
                if let Some(old_frame) = self.last_frame.replace(new_frame) {
                    guard.spare = Some(old_frame);
                }
            }
        }

        let Some(frame) = self.last_frame.as_ref() else {
            return Ok(false);
        };
        self.stream_size = (frame.width, frame.height);

        let (crop_x, crop_y) = if self.is_window_stream {
            (0, 0)
        } else {
            (region.x - self.place.x, region.y - self.place.y)
        };
        // An output below the largest scale has fewer pixels than its place on the desktop.
        if !self.is_window_stream && (frame.width, frame.height) != (self.place.width, self.place.height) && !self.place.is_empty() {
            fill_opaque_black(dst_bgra);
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

/// Whether the user, or a rule of theirs, said no: asking again would go around that.
fn is_portal_cancel(err: &ashpd::Error) -> bool {
    matches!(
        err,
        ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(PortalError::Cancelled(_) | PortalError::NotAllowed(_))
    )
}

fn save_token_store(store: &TokenStore, path: Option<&std::path::Path>) {
    let Some(path) = path else {
        return;
    };
    if let Err(err) = store.save(path) {
        log::warn!("Could not save ScreenCast restore token store: {err}");
    }
}

fn remove_and_save_token(
    store: &mut TokenStore,
    path: Option<&std::path::Path>,
    key: Option<&str>,
) {
    if let Some(key) = key
        && store.remove(key)
    {
        save_token_store(store, path);
    }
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
    ready: &StreamReady,
) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None).context("Failed to initialize PipeWire MainLoop")?;
    let context = ContextRc::new(&main_loop, None).context("Failed to initialize PipeWire Context")?;
    let core = context.connect_fd_rc(pw_fd, None).context("Failed to connect PipeWire remote fd")?;

    let stream = StreamRc::new(
        core,
        "ShareX Screen Recorder",
        properties! {
            *MEDIA_TYPE => "Video",
            *MEDIA_CATEGORY => "Capture",
            *MEDIA_ROLE => "Screen",
        },
    )
    .context("Failed to create PipeWire video stream")?;

    let shared_state = Arc::clone(&shared);
    let shared_proc = Arc::clone(&shared);
    let ready = ready.clone();
    let loop_err = main_loop.clone();

    let _listener = stream
        .add_local_listener_with_user_data(PwVideoUserData {
            format: VideoInfoRaw::default(),
        })
        .state_changed(move |_, _, _old, new| match new {
            StreamState::Streaming => ready.answer(Ok(())),
            StreamState::Error(msg) => {
                shared_state.disconnected.store(true, Ordering::Release);
                shared_state.cond.notify_all();
                ready.answer(Err(anyhow!("PipeWire video stream error: {msg}")));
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
            // The compositor's word for a buffer without a picture: only the cursor moved, or the frame could not be drawn.
            // What it holds is an older frame or nothing.
            if chunk.flags().contains(ChunkFlags::CORRUPTED) {
                return;
            }
            let offset = chunk.offset() as usize;
            let chunk_size = chunk.size() as usize;
            let raw_stride = chunk.stride();
            let stride = if raw_stride > 0 {
                raw_stride as usize
            } else {
                (size.width as usize) * frame_fmt.bytes_per_pixel()
            };

            // Recycle only a spare buffer without holding the lock across mmap or memcpy; keep `latest` intact on failure.
            let mut frame = shared_proc
                .frames
                .lock()
                .ok()
                .map(|mut guard| guard.take_copy_buffer())
                .unwrap_or_else(PortalFrame::empty);

            let ok = if let Some(slice) = data0.data() {
                copy_chunk_into(slice, offset, chunk_size, &mut frame.data)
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
                        let copied = copy_chunk_into(bytes, offset, chunk_size, &mut frame.data);
                        unsafe {
                            libc::munmap(ptr, map_len);
                        }
                        copied
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if let Ok(mut guard) = shared_proc.frames.lock() {
                if ok {
                    frame.width = size.width;
                    frame.height = size.height;
                    frame.stride = stride;
                    frame.format = frame_fmt;
                }
                if guard.finish_copy(frame, ok) {
                    shared_proc.cond.notify_all();
                }
            }
        })
        .register()
        .context("Failed to register PipeWire video stream listener")?;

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

    let (values, _) = PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(obj))
        .map_err(|_| anyhow!("Failed to serialize PipeWire video format pod"))?;
    let values = values.into_inner();
    let pod = Pod::from_bytes(&values).context("Invalid PipeWire video format pod")?;

    let mut params = [pod];
    stream
        .connect(
            Direction::Input,
            Some(node_id),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .context("PipeWire video stream connect failed")?;

    let loop_quit = main_loop.clone();
    let _quit_watch = quit_rx.attach(main_loop.loop_(), move |_| {
        loop_quit.quit();
    });

    main_loop.run();

    shared.disconnected.store(true, Ordering::Release);
    shared.cond.notify_all();
    let _ = stream.disconnect();
    Ok(())
}

/// Copies what a PipeWire chunk of `size` bytes (all there are when it says none) at `offset` holds of `bytes`
/// into `dst`, reusing `dst`'s allocation across frames.
fn copy_chunk_into(bytes: &[u8], offset: usize, size: usize, dst: &mut Vec<u8>) -> bool {
    let end = if size > 0 { offset.saturating_add(size).min(bytes.len()) } else { bytes.len() };
    if offset >= end {
        return false;
    }
    dst.clear();
    dst.extend_from_slice(&bytes[offset..end]);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chunk_is_read_within_its_buffer() {
        let bytes = [1, 2, 3, 4];
        let mut buf = Vec::new();
        assert!(copy_chunk_into(&bytes, 1, 2, &mut buf));
        assert_eq!(buf, vec![2, 3]);
        assert!(copy_chunk_into(&bytes, 1, 9, &mut buf));
        assert_eq!(buf, vec![2, 3, 4]);
        assert!(copy_chunk_into(&bytes, 2, 0, &mut buf));
        assert_eq!(buf, vec![3, 4]);
        assert!(!copy_chunk_into(&bytes, 4, 0, &mut buf));
    }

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

    #[test]
    fn detects_a_refusal_only() {
        assert!(is_portal_cancel(&ashpd::Error::Response(ResponseError::Cancelled)));
        assert!(is_portal_cancel(&ashpd::Error::Portal(PortalError::Cancelled("denied".into()))));
        assert!(is_portal_cancel(&ashpd::Error::Portal(PortalError::NotAllowed("denied".into()))));
        assert!(!is_portal_cancel(&ashpd::Error::Response(ResponseError::Other)));
        assert!(!is_portal_cancel(&ashpd::Error::Portal(PortalError::Failed("bad token".into()))));
        assert!(!is_portal_cancel(&ashpd::Error::NoResponse));
    }

    #[test]
    fn failed_copy_preserves_latest_portal_frame() {
        let mut buf = PortalFrameBuffer {
            latest: Some(PortalFrame {
                width: 64,
                height: 36,
                stride: 256,
                format: FrameFormat::Bgra8,
                data: vec![42; 16],
            }),
            spare: None,
        };

        let failed = buf.take_copy_buffer();
        assert!(failed.data.is_empty());
        assert_eq!(buf.latest.as_ref().unwrap().data, vec![42; 16]);
        assert!(!buf.finish_copy(failed, false));
        assert_eq!(buf.latest.as_ref().unwrap().width, 64);
        assert_eq!(buf.latest.as_ref().unwrap().data, vec![42; 16]);
        assert!(buf.spare.is_some());

        let mut next = buf.take_copy_buffer();
        next.width = 128;
        next.height = 72;
        next.data = vec![99; 16];
        assert!(buf.finish_copy(next, true));
        assert_eq!(buf.latest.as_ref().unwrap().width, 128);
        assert_eq!(buf.latest.as_ref().unwrap().data, vec![99; 16]);
        assert_eq!(buf.spare.as_ref().unwrap().data, vec![42; 16]);
    }
}
