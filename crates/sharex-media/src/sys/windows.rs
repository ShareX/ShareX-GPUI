//! Windows: Media Foundation's media engine in frame server mode (`WindowsMediaPlayer`). The engine lives on a thread of
//! its own (an MTA): commands reach it through a channel, its events through another, and the newest frame is copied
//! out through a WIC bitmap into shared state. As in ShareX, seeks and frame steps run one at a time; the next waits
//! for the engine to report the last one done.

use crate::{Frame, MediaInfo, Status};
use anyhow::{anyhow, Context, Result};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, BSTR, HRESULT};
use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmap, IWICImagingFactory, WICBitmapCacheOnDemand, WICBitmapLockRead, WICRect,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::SetEvent;

pub const SUPPORTED: bool = true;

enum Command {
    Play,
    Pause,
    Seek(f64),
    Step(bool),
    Volume(f64),
    Muted(bool),
    Close,
}

#[derive(Default)]
struct Shared {
    status: Status,
    playing: bool,
    ended: bool,
    position: f64,
    frame: Option<Frame>,
    /// Goes up whenever anything above changes.
    version: u64,
}

pub struct Player {
    commands: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
}

/// How long a seek or a frame step may take before the next one is let through anyway.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

#[implement(IMFMediaEngineNotify)]
struct Notify {
    /// The event and its second parameter (an HRESULT for the error events).
    events: Mutex<Sender<(u32, u32)>>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    /// Media Foundation holds its own lock here: the engine is never called back from this, only told about it.
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> windows_core::Result<()> {
        // NOTIFYSTABLESTATE is the one event that wants an answer at once: its first parameter is an event to set.
        if MF_MEDIA_ENGINE_EVENT(event as i32) == MF_MEDIA_ENGINE_EVENT_NOTIFYSTABLESTATE {
            if param1 != 0 {
                // SAFETY: the engine hands an event handle it owns, valid for this call.
                let _ = unsafe { SetEvent(HANDLE(param1 as *mut core::ffi::c_void)) };
            }
            return Ok(());
        }
        if let Ok(tx) = self.events.lock() {
            let _ = tx.send((event, param2));
        }
        Ok(())
    }
}

/// The error an error event carries, or `fallback` when it carries none.
fn event_error(code: u32, fallback: &str) -> anyhow::Error {
    let hr = HRESULT(code as i32);
    if hr.is_err() { anyhow!("{}", windows_core::Error::from_hresult(hr).message()) } else { anyhow!("{fallback}") }
}

/// The time of the newest frame, if one came since the last call. `OnVideoStreamTick` answers S_FALSE when none did,
/// which the wrapper turns into a time of 0, so the call is made raw.
fn new_frame_time(engine: &IMFMediaEngine) -> Option<i64> {
    let mut pts = 0i64;
    // SAFETY: a call through the interface's own vtable with a valid out pointer.
    let hr = unsafe { (Interface::vtable(engine).OnVideoStreamTick)(Interface::as_raw(engine), &mut pts) };
    (hr.0 == 0 && pts >= 0).then_some(pts)
}

impl Player {
    /// Media Foundation decodes by itself: `_ffmpeg` is for the other systems.
    pub fn open(path: &Path, _ffmpeg: &Path) -> Result<Player> {
        anyhow::ensure!(path.is_file(), "{} does not exist", path.display());
        let (commands, rx) = channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let state = shared.clone();
        let url = path.to_string_lossy().into_owned();
        std::thread::Builder::new()
            .name("media-engine".into())
            .spawn(move || {
                if let Err(e) = run(&url, rx, &state) {
                    log::warn!("video playback failed: {e:#}");
                    if let Ok(mut s) = state.lock() {
                        if !matches!(s.status, Status::Invalid) {
                            s.status = Status::Failed(format!("{e:#}"));
                        }
                        s.playing = false;
                        s.version += 1;
                    }
                }
            })
            .context("starting the media engine thread")?;
        Ok(Player { commands, shared })
    }

    fn send(&self, c: Command) {
        let _ = self.commands.send(c);
    }

    fn read<T>(&self, f: impl FnOnce(&Shared) -> T) -> T {
        f(&self.shared.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn status(&self) -> Status {
        self.read(|s| s.status.clone())
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn is_playing(&self) -> bool {
        self.read(|s| s.playing)
    }

    pub fn is_ended(&self) -> bool {
        self.read(|s| s.ended)
    }

    pub fn position(&self) -> f64 {
        self.read(|s| s.position)
    }

    pub fn seek(&self, seconds: f64) {
        self.send(Command::Seek(seconds));
    }

    pub fn step(&self, forward: bool) {
        self.send(Command::Step(forward));
    }

    pub fn set_volume(&self, volume: f64) {
        self.send(Command::Volume(volume));
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(Command::Muted(muted));
    }

    pub fn take_frame(&self) -> Option<Frame> {
        self.shared.lock().ok()?.frame.take()
    }

    pub fn version(&self) -> u64 {
        self.read(|s| s.version)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.send(Command::Close);
    }
}

/// COM and Media Foundation for the engine thread.
struct Session;

impl Session {
    fn start() -> Result<Session> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().context("CoInitializeEx")?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e).context("MFStartup");
            }
        }
        Ok(Session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// The WIC bitmap frames are copied into, at the video's size.
struct Target {
    bitmap: IWICBitmap,
    width: u32,
    height: u32,
}

impl Target {
    fn new(factory: &IWICImagingFactory, width: u32, height: u32) -> Result<Target> {
        let bitmap = unsafe { factory.CreateBitmap(width, height, &GUID_WICPixelFormat32bppBGRA, WICBitmapCacheOnDemand) }.context("CreateBitmap")?;
        Ok(Target { bitmap, width, height })
    }

    /// `TransferVideoFrame` into the bitmap, then its pixels.
    fn grab(&self, engine: &IMFMediaEngine, position: f64) -> Result<Frame> {
        let rect = RECT { left: 0, top: 0, right: self.width as i32, bottom: self.height as i32 };
        unsafe { engine.TransferVideoFrame(&self.bitmap, None, &rect, None) }.context("TransferVideoFrame")?;
        let lock_rect = WICRect { X: 0, Y: 0, Width: self.width as i32, Height: self.height as i32 };
        let lock = unsafe { self.bitmap.Lock(&lock_rect, WICBitmapLockRead.0 as u32) }.context("Lock")?;
        let stride = unsafe { lock.GetStride() }? as usize;
        let mut size = 0u32;
        let mut data = std::ptr::null_mut();
        unsafe { lock.GetDataPointer(&mut size, &mut data) }.context("GetDataPointer")?;
        let row = self.width as usize * 4;
        anyhow::ensure!(!data.is_null() && stride >= row && size as usize >= stride * (self.height as usize - 1) + row, "frame buffer too small");
        let mut bgra = Vec::with_capacity(row * self.height as usize);
        for y in 0..self.height as usize {
            // SAFETY: the lock holds the buffer for `size` bytes, checked above for every row.
            let line = unsafe { std::slice::from_raw_parts(data.add(y * stride), row) };
            bgra.extend_from_slice(line);
        }
        // The engine leaves alpha at 0 in BGRX output; video is opaque.
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Ok(Frame { width: self.width, height: self.height, bgra, position })
    }
}

fn run(url: &str, commands: Receiver<Command>, shared: &Arc<Mutex<Shared>>) -> Result<()> {
    let _session = Session::start()?;
    let (events_tx, events) = channel::<(u32, u32)>();
    let notify: IMFMediaEngineNotify = Notify { events: Mutex::new(events_tx) }.into();
    let engine: IMFMediaEngine = unsafe {
        let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER).context("the media engine factory")?;
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 2)?;
        let attributes = attributes.ok_or_else(|| anyhow!("MFCreateAttributes gave nothing"))?;
        attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        // Frame server mode: no window; frames are pulled with `TransferVideoFrame`.
        attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
        factory.CreateInstance(0, &attributes).context("creating the media engine")?
    };
    let engine_ex: IMFMediaEngineEx = engine.cast().context("IMFMediaEngineEx")?;
    let wic: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.context("the WIC factory")?;
    unsafe { engine.SetSource(&BSTR::from(url)) }.context("SetSource")?;

    let mut target: Option<Target> = None;
    let mut last_pts: Option<i64> = None;
    let mut pending_seek: Option<f64> = None;
    let mut pending_steps: i32 = 0;
    let mut play_when_ready = false;
    let mut busy: Option<Instant> = None;
    let mut loaded = false;
    let mut duration = 0.0;
    let set = |f: &dyn Fn(&mut Shared)| {
        if let Ok(mut s) = shared.lock() {
            f(&mut s);
            s.version += 1;
        }
    };
    // Not a video ShareX can play: no picture, or no length (`VideoTrimmer_InvalidVideo`).
    let invalid = || {
        set(&|s| s.status = Status::Invalid);
        anyhow!("not a playable video")
    };

    let result = (|| -> Result<()> {
        loop {
            // The engine's events.
            while let Ok((event, code)) = events.try_recv() {
                let event = MF_MEDIA_ENGINE_EVENT(event as i32);
                if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA {
                    if !unsafe { engine.HasVideo() }.as_bool() {
                        return Err(invalid());
                    }
                    let (mut w, mut h) = (0u32, 0u32);
                    unsafe { engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }.ok();
                    if w > 0 && h > 0 {
                        target = Some(Target::new(&wic, w, h)?);
                    }
                } else if event == MF_MEDIA_ENGINE_EVENT_CANPLAY && !loaded {
                    duration = unsafe { engine.GetDuration() };
                    if !unsafe { engine.HasVideo() }.as_bool() || !duration.is_finite() || duration <= 0.0 {
                        return Err(invalid());
                    }
                    let (mut w, mut h) = (0u32, 0u32);
                    unsafe { engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }.ok();
                    loaded = true;
                    let info = MediaInfo { duration, width: w, height: h };
                    set(&|s| s.status = Status::Ready(info));
                } else if event == MF_MEDIA_ENGINE_EVENT_FORMATCHANGE {
                    let (mut w, mut h) = (0u32, 0u32);
                    unsafe { engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }.ok();
                    if w > 0 && h > 0 && target.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
                        target = Some(Target::new(&wic, w, h)?);
                    }
                } else if event == MF_MEDIA_ENGINE_EVENT_SEEKED || event == MF_MEDIA_ENGINE_EVENT_FRAMESTEPCOMPLETED {
                    busy = None;
                    // A paused engine draws the frame it moved to.
                    last_pts = None;
                } else if event == MF_MEDIA_ENGINE_EVENT_ENDED {
                    // An end queued before a seek can arrive after it: only a real end stops playback.
                    if unsafe { engine.IsEnded() }.as_bool() && busy.is_none() && pending_seek.is_none() {
                        play_when_ready = false;
                        set(&|s| {
                            s.ended = true;
                            s.playing = false;
                        });
                    }
                } else if event == MF_MEDIA_ENGINE_EVENT_ERROR
                    || event == MF_MEDIA_ENGINE_EVENT_STREAMRENDERINGERROR
                    || event == MF_MEDIA_ENGINE_EVENT_RESOURCELOST
                {
                    return Err(event_error(code, "the media engine could not play the video"));
                }
            }

            // Commands, with seeks and steps queued while one runs (`RunPendingOperation`).
            loop {
                match commands.try_recv() {
                    Ok(Command::Close) | Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Ok(Command::Play) => {
                        play_when_ready = true;
                        set(&|s| s.ended = false);
                    }
                    Ok(Command::Pause) => {
                        play_when_ready = false;
                        if loaded {
                            unsafe { engine.Pause() }.ok();
                        }
                    }
                    Ok(Command::Seek(t)) => {
                        pending_seek = Some(t);
                        pending_steps = 0;
                        set(&|s| s.ended = false);
                    }
                    Ok(Command::Step(forward)) => {
                        play_when_ready = false;
                        if loaded {
                            unsafe { engine.Pause() }.ok();
                        }
                        pending_steps = (pending_steps + if forward { 1 } else { -1 }).clamp(-60, 60);
                    }
                    Ok(Command::Volume(v)) => unsafe { engine.SetVolume(v) }.ok().unwrap_or(()),
                    Ok(Command::Muted(m)) => unsafe { engine.SetMuted(m) }.ok().unwrap_or(()),
                }
            }
            if busy.is_some_and(|since| since.elapsed() > BUSY_TIMEOUT) {
                log::debug!("the media engine did not finish a seek or a frame step; going on");
                busy = None;
            }
            if loaded && busy.is_none() {
                if let Some(t) = pending_seek.take() {
                    // Seeking exactly to the end has no frame to show; stop just before it.
                    let t = if t.is_finite() { t.clamp(0.0, (duration - 0.000001).max(0.0)) } else { 0.0 };
                    busy = Some(Instant::now());
                    // Normal seeks decode to the time asked for; approximate ones stop at a key frame.
                    unsafe { engine_ex.SetCurrentTimeEx(t, MF_MEDIA_ENGINE_SEEK_MODE_NORMAL) }.context("seeking")?;
                } else if pending_steps != 0 {
                    let forward = pending_steps > 0;
                    pending_steps += if forward { -1 } else { 1 };
                    busy = Some(Instant::now());
                    unsafe { engine_ex.FrameStep(forward) }.context("stepping a frame")?;
                } else if play_when_ready && unsafe { engine.IsPaused() }.as_bool() {
                    if unsafe { engine.IsEnded() }.as_bool() {
                        unsafe { engine.SetCurrentTime(0.0) }.ok();
                    }
                    unsafe { engine.Play() }.context("playing")?;
                }
            }

            // The newest frame.
            if let Some(t) = &target
                && let Some(pts) = new_frame_time(&engine)
                && last_pts != Some(pts)
            {
                last_pts = Some(pts);
                let position = unsafe { engine.GetCurrentTime() };
                match t.grab(&engine, position) {
                    // Moved in, not through `set`, whose `Fn` would copy the whole frame each time.
                    Ok(frame) => {
                        if let Ok(mut s) = shared.lock() {
                            s.frame = Some(frame);
                            s.version += 1;
                        }
                    }
                    Err(e) => log::debug!("copying a video frame failed: {e:#}"),
                }
            }
            let mut playing = false;
            if loaded {
                let position = unsafe { engine.GetCurrentTime() };
                let position = if position.is_finite() { position.clamp(0.0, duration) } else { 0.0 };
                playing = !unsafe { engine.IsPaused() }.as_bool() && !unsafe { engine.IsEnded() }.as_bool();
                if let Ok(mut s) = shared.lock()
                    && (s.position != position || s.playing != playing)
                {
                    s.position = position;
                    s.playing = playing;
                    s.version += 1;
                }
            }
            // Frames come often while playing or moving; a paused engine only needs to hear its commands.
            let active = playing || busy.is_some() || pending_seek.is_some() || pending_steps != 0 || play_when_ready || !loaded;
            std::thread::sleep(Duration::from_millis(if active { 5 } else { 20 }));
        }
    })();
    unsafe {
        let _ = engine.Shutdown();
    }
    result
}

/// `NativeVideoThumbnails.CreateAsync`: a Source Reader of its own, so the filmstrip never moves the player. Each
/// frame is the first one at or after its time, scaled by the reader's video processor to fit `max`.
pub fn thumbnails(path: &Path, _ffmpeg: &Path, duration: f64, count: usize, max: (u32, u32), cancel: &std::sync::atomic::AtomicBool) -> Result<Vec<Frame>> {
    use std::sync::atomic::Ordering;
    use windows::core::HSTRING;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Variant::VT_I8;

    let _session = Session::start()?;
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let reader = unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(|| anyhow!("MFCreateAttributes gave nothing"))?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attributes).context("opening the video")?
    };
    unsafe {
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
    }
    let native = unsafe { reader.GetNativeMediaType(stream, 0) }.context("the video's format")?;
    let size = unsafe { native.GetUINT64(&MF_MT_FRAME_SIZE) }?;
    let (width, height) = ((size >> 32) as u32, size as u32);
    anyhow::ensure!(width > 0 && height > 0, "the video has no size");
    let scale = (max.0 as f64 / width as f64).min(max.1 as f64 / height as f64);
    let tw = (((width as f64 * scale) as u32) & !1).max(2);
    let th = (((height as f64 * scale) as u32) & !1).max(2);
    unsafe {
        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, ((tw as u64) << 32) | th as u64)?;
        output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        reader.SetCurrentMediaType(stream, None, &output).context("asking for RGB frames")?;
    }
    let mut frames = Vec::with_capacity(count);
    for i in 0..count {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
        let target = duration * i as f64 / count as f64;
        let ticks = (target * 10_000_000.0) as i64;
        let mut position = PROPVARIANT::default();
        // SAFETY: a zeroed PROPVARIANT made a VT_I8, which is what `SetCurrentPosition` reads.
        unsafe {
            let inner = &mut *position.Anonymous.Anonymous;
            inner.vt = VT_I8;
            inner.Anonymous.hVal = ticks;
            reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &position).context("seeking")?;
        }
        loop {
            anyhow::ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
            let (mut flags, mut timestamp) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut timestamp), Some(&mut sample)) }.context("reading a frame")?;
            if let Some(sample) = sample
                && timestamp >= ticks
            {
                let current = unsafe { reader.GetCurrentMediaType(stream) }?;
                frames.push(copy_sample(&sample, &current, target)?);
                break;
            }
            anyhow::ensure!(flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0, "the video could not be read");
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
    }
    Ok(frames)
}

/// `CopyBitmap`: an RGB32 sample's pixels, top row first.
fn copy_sample(sample: &IMFSample, media_type: &IMFMediaType, position: f64) -> Result<Frame> {
    let size = unsafe { media_type.GetUINT64(&MF_MT_FRAME_SIZE) }?;
    let (width, height) = ((size >> 32) as u32, size as u32);
    anyhow::ensure!((1..=4096).contains(&width) && (1..=4096).contains(&height), "bad frame size {width}x{height}");
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
    let row = width as usize * 4;
    let mut bgra = Vec::with_capacity(row * height as usize);
    let copy = |scan: *const u8, stride: isize, bgra: &mut Vec<u8>| {
        for y in 0..height as isize {
            // SAFETY: the buffer is locked and holds `height` rows `stride` apart, each at least `row` bytes (checked).
            bgra.extend_from_slice(unsafe { std::slice::from_raw_parts(scan.offset(y * stride), row) });
        }
    };
    if let Ok(buffer2d) = buffer.cast::<IMF2DBuffer>() {
        let (mut scan, mut stride) = (std::ptr::null_mut(), 0i32);
        unsafe { buffer2d.Lock2D(&mut scan, &mut stride) }?;
        let ok = !scan.is_null() && stride.unsigned_abs() as usize >= row;
        if ok {
            copy(scan, stride as isize, &mut bgra);
        }
        unsafe { buffer2d.Unlock2D() }?;
        anyhow::ensure!(ok, "frame buffer too small");
    } else {
        let stride = unsafe { media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map(|s| s as i32).unwrap_or(row as i32);
        let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
        unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }?;
        let ok = !data.is_null() && stride.unsigned_abs() as usize >= row && stride.unsigned_abs() as usize * height as usize <= length as usize;
        if ok {
            // A negative stride means bottom-up rows: the first row shown is the last in memory.
            let first = if stride < 0 { unsafe { data.add(stride.unsigned_abs() as usize * (height as usize - 1)) } } else { data };
            copy(first, stride as isize, &mut bgra);
        }
        unsafe { buffer.Unlock() }?;
        anyhow::ensure!(ok, "frame buffer too small");
    }
    for px in bgra.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    Ok(Frame { width, height, bgra, position })
}
