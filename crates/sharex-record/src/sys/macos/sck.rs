//! Audited `objc2` bindings for Apple's `ScreenCaptureKit.framework` (macOS 13+, with
//! runtime-checked macOS 15+ microphone capture support).

use super::config::{MacDisplayInfo, PointRect, StreamConfigPlan};
use anyhow::{Context, Result, anyhow, bail};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_core_foundation::{CFString, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGDisplayPixelsHigh,
    CGDisplayPixelsWide, CGError, CGGetActiveDisplayList, kCGColorSpaceSRGB,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::kCVImageBufferYCbCrMatrix_ITU_R_709_2;
use objc2_foundation::{NSArray, NSError, NSString};
use std::ptr::NonNull;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {}

/// `SCStreamOutputType` values from `<ScreenCaptureKit/SCStream.h>`.
pub const SC_STREAM_OUTPUT_TYPE_SCREEN: isize = 0;
pub const SC_STREAM_OUTPUT_TYPE_AUDIO: isize = 1;
/// `SCStreamOutputTypeMicrophone` (macOS 15.0+).
pub const SC_STREAM_OUTPUT_TYPE_MICROPHONE: isize = 2;

const SCK_TIMEOUT: Duration = Duration::from_secs(10);

/// Wrapper allowing a retained Objective-C object to move across a channel or worker thread.
///
/// Safety: ScreenCaptureKit objects (`SCShareableContent`, `SCDisplay`, `SCWindow`,
/// `SCContentFilter`, `SCStreamConfiguration`, `SCStream`) are thread-safe reference-counted
/// Foundation/ScreenCaptureKit objects that Apple explicitly dispatches across queues.
pub struct SendObj(Retained<AnyObject>);

// SAFETY: ScreenCaptureKit API objects are thread-safe ref-counted Objective-C objects.
unsafe impl Send for SendObj {}
unsafe impl Sync for SendObj {}

impl SendObj {
    pub fn as_obj(&self) -> &AnyObject {
        &self.0
    }
}

/// Snapshot of shareable displays and windows returned by `SCShareableContent`.
pub struct ShareableContent {
    raw: SendObj,
}

impl ShareableContent {
    /// Fetches shareable content synchronously with a bounded timeout.
    pub fn fetch_sync() -> Result<Self> {
        let cls = AnyClass::get(c"SCShareableContent")
            .ok_or_else(|| anyhow!("ScreenCaptureKit.framework is unavailable on this macOS version."))?;

        let (tx, rx) = mpsc::sync_channel::<Result<SendObj, String>>(1);
        let tx = Mutex::new(Some(tx));

        let block = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
            let result = if !error.is_null() {
                // SAFETY: `error` is a valid `NSError` provided by ScreenCaptureKit.
                let desc = unsafe { (&*error).localizedDescription().to_string() };
                Err(desc)
            } else if !content.is_null() {
                // SAFETY: `content` is a valid `SCShareableContent`; retain before crossing threads.
                match unsafe { Retained::retain(content) } {
                    Some(retained) => Ok(SendObj(retained)),
                    None => Err("SCShareableContent completion returned null.".into()),
                }
            } else {
                Err("SCShareableContent completion returned neither content nor error.".into())
            };
            if let Some(sender) = tx.lock().unwrap().take() {
                let _ = sender.send(result);
            }
        });

        unsafe {
            let _: () = msg_send![
                cls,
                getShareableContentExcludingDesktopWindows: false,
                onScreenWindowsOnly: false,
                completionHandler: &*block
            ];
        }

        let raw = rx
            .recv_timeout(SCK_TIMEOUT)
            .map_err(|_| anyhow!("Timed out waiting for ScreenCaptureKit shareable content."))?
            .map_err(|e| anyhow!("ScreenCaptureKit shareable content query failed: {e}"))?;

        Ok(Self { raw })
    }

    /// Returns all active `SCDisplay` objects paired with their physical/logical geometry.
    pub fn displays(&self) -> Vec<(SendObj, MacDisplayInfo)> {
        let array: Retained<NSArray<AnyObject>> = unsafe { msg_send![self.raw.as_obj(), displays] };
        let count = array.count();
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let disp = array.objectAtIndex(i);
            let display_id: u32 = unsafe { msg_send![&*disp, displayID] };
            let sc_width: isize = unsafe { msg_send![&*disp, width] };
            let sc_height: isize = unsafe { msg_send![&*disp, height] };
            let info = display_info(display_id, (sc_width.max(0) as u32, sc_height.max(0) as u32));
            out.push((SendObj(disp), info));
        }
        out
    }

    /// Finds an `SCWindow` matching a `CGWindowID` (`u32`) and returns the object and its frame in points.
    pub fn find_window(&self, window_id: u32) -> Option<(SendObj, CGRect)> {
        let array: Retained<NSArray<AnyObject>> = unsafe { msg_send![self.raw.as_obj(), windows] };
        let count = array.count();
        for i in 0..count {
            let win = array.objectAtIndex(i);
            let id: u32 = unsafe { msg_send![&*win, windowID] };
            if id == window_id {
                let frame: CGRect = unsafe { msg_send![&*win, frame] };
                return Some((SendObj(win), frame));
            }
        }
        None
    }

    /// Collects all `SCWindow` instances whose `windowID` appears in `excluded_ids`.
    pub fn matching_windows(&self, excluded_ids: &[u32]) -> Vec<SendObj> {
        if excluded_ids.is_empty() {
            return Vec::new();
        }
        let array: Retained<NSArray<AnyObject>> = unsafe { msg_send![self.raw.as_obj(), windows] };
        let count = array.count();
        let mut out = Vec::new();
        for i in 0..count {
            let win = array.objectAtIndex(i);
            let id: u32 = unsafe { msg_send![&*win, windowID] };
            if excluded_ids.contains(&id) {
                out.push(SendObj(win));
            }
        }
        out
    }
}

/// Builds an `SCContentFilter` targeting a single desktop-independent `SCWindow`.
pub fn make_window_content_filter(window: &SendObj) -> Result<SendObj> {
    let cls = AnyClass::get(c"SCContentFilter")
        .ok_or_else(|| anyhow!("SCContentFilter class unavailable."))?;
    let filter: Option<Retained<AnyObject>> = unsafe {
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        let raw: *mut AnyObject = msg_send![alloc, initWithDesktopIndependentWindow: window.as_obj()];
        Retained::from_raw(raw)
    };
    filter
        .map(SendObj)
        .ok_or_else(|| anyhow!("SCContentFilter initWithDesktopIndependentWindow failed."))
}

/// Builds an `SCContentFilter` targeting a display while excluding specific `SCWindow`s
/// (`initWithDisplay:excludingWindows:`).
pub fn make_display_content_filter(display: &SendObj, excluded_windows: &[SendObj]) -> Result<SendObj> {
    let cls = AnyClass::get(c"SCContentFilter")
        .ok_or_else(|| anyhow!("SCContentFilter class unavailable."))?;
    let refs: Vec<&AnyObject> = excluded_windows.iter().map(SendObj::as_obj).collect();
    let ns_excluded = NSArray::from_slice(&refs);
    let filter: Option<Retained<AnyObject>> = unsafe {
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        let raw: *mut AnyObject = msg_send![alloc, initWithDisplay: display.as_obj(), excludingWindows: &*ns_excluded];
        Retained::from_raw(raw)
    };
    filter
        .map(SendObj)
        .ok_or_else(|| anyhow!("SCContentFilter initWithDisplay:excludingWindows failed."))
}

/// Builds an `SCStreamConfiguration` from a validated [`StreamConfigPlan`].
pub fn make_stream_configuration(
    plan: &StreamConfigPlan,
    microphone_device_id: Option<&str>,
) -> Result<SendObj> {
    let cls = AnyClass::get(c"SCStreamConfiguration")
        .ok_or_else(|| anyhow!("SCStreamConfiguration class unavailable."))?;
    let cfg: Option<Retained<AnyObject>> = unsafe {
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        let raw: *mut AnyObject = msg_send![alloc, init];
        Retained::from_raw(raw)
    };
    let cfg = cfg.ok_or_else(|| anyhow!("SCStreamConfiguration init failed."))?;

    unsafe {
        let _: () = msg_send![&*cfg, setWidth: plan.width as usize];
        let _: () = msg_send![&*cfg, setHeight: plan.height as usize];
        let min_interval = CMTime::new(plan.frame_interval_value, plan.frame_interval_timescale);
        let _: () = msg_send![&*cfg, setMinimumFrameInterval: min_interval];
        let _: () = msg_send![&*cfg, setShowsCursor: plan.shows_cursor];
        let _: () = msg_send![&*cfg, setPixelFormat: plan.pixel_format];
        let _: () = msg_send![&*cfg, setQueueDepth: plan.queue_depth];
        let _: () = msg_send![&*cfg, setScalesToFit: false];

        if let Some(rect) = plan.source_rect {
            let cg_rect = CGRect {
                origin: CGPoint {
                    x: rect.x,
                    y: rect.y,
                },
                size: CGSize {
                    width: rect.width,
                    height: rect.height,
                },
            };
            let _: () = msg_send![&*cfg, setSourceRect: cg_rect];
        }

        if plan.hdr_tone_mapping {
            let set_cs: bool = msg_send![&*cfg, respondsToSelector: sel!(setColorSpaceName:)];
            if set_cs {
                let cs_ptr: *const CFString = kCGColorSpaceSRGB;
                let _: () = msg_send![&*cfg, setColorSpaceName: cs_ptr];
            }
            let set_cm: bool = msg_send![&*cfg, respondsToSelector: sel!(setColorMatrix:)];
            if set_cm {
                let cm_ptr: *const CFString = kCVImageBufferYCbCrMatrix_ITU_R_709_2;
                let _: () = msg_send![&*cfg, setColorMatrix: cm_ptr];
            }
        }

        let has_audio_sel: bool = msg_send![&*cfg, respondsToSelector: sel!(setCapturesAudio:)];
        if has_audio_sel {
            let _: () = msg_send![&*cfg, setCapturesAudio: plan.captures_audio];
            if plan.captures_audio {
                let _: () = msg_send![&*cfg, setSampleRate: plan.audio_sample_rate];
                let _: () = msg_send![&*cfg, setChannelCount: plan.audio_channel_count];
                let has_excl: bool =
                    msg_send![&*cfg, respondsToSelector: sel!(setExcludesCurrentProcessAudio:)];
                if has_excl {
                    let _: () = msg_send![&*cfg, setExcludesCurrentProcessAudio: false];
                }
            }
        }

        if plan.capture_microphone_via_sck {
            let has_mic: bool = msg_send![&*cfg, respondsToSelector: sel!(setCaptureMicrophone:)];
            if has_mic {
                let _: () = msg_send![&*cfg, setCaptureMicrophone: true];
                if let Some(uid) = microphone_device_id
                    && !uid.trim().is_empty()
                {
                    let has_uid: bool =
                        msg_send![&*cfg, respondsToSelector: sel!(setMicrophoneCaptureDeviceID:)];
                    if has_uid {
                        let ns_uid = NSString::from_str(uid);
                        let _: () = msg_send![&*cfg, setMicrophoneCaptureDeviceID: &*ns_uid];
                    }
                }
            }
        }
    }

    Ok(SendObj(cfg))
}

/// Callback sink invoked on the ScreenCaptureKit serial dispatch queue for each output sample
/// or stream error.
pub trait StreamCallbacks: Send + Sync + 'static {
    fn on_sample(&self, sample_buffer: &CMSampleBuffer, output_type: isize);
    fn on_error(&self, message: String);
}

struct HandlerIvars {
    callbacks: Arc<dyn StreamCallbacks>,
}

define_class!(
    // SAFETY:
    // - `NSObject` has no subclassing requirements.
    // - `ShareXSCStreamHandler` implements no custom `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "ShareXSCStreamHandler"]
    #[ivars = HandlerIvars]
    struct ShareXSCStreamHandler;

    unsafe impl NSObjectProtocol for ShareXSCStreamHandler {}

    impl ShareXSCStreamHandler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output_sample_buffer(
            &self,
            _stream: *const AnyObject,
            sample_buffer: *mut CMSampleBuffer,
            output_type: isize,
        ) {
            if let Some(ptr) = NonNull::new(sample_buffer) {
                // SAFETY: ScreenCaptureKit passes a valid `CMSampleBuffer` for the duration of the callback.
                let sbuf = unsafe { ptr.as_ref() };
                self.ivars().callbacks.on_sample(sbuf, output_type);
            }
        }

        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop_with_error(&self, _stream: *const AnyObject, error: *const NSError) {
            let msg = if error.is_null() {
                "ScreenCaptureKit stream stopped unexpectedly.".to_string()
            } else {
                // SAFETY: `error` is a valid `NSError` provided by ScreenCaptureKit.
                unsafe { (&*error).localizedDescription().to_string() }
            };
            self.ivars().callbacks.on_error(msg);
        }
    }
);

impl ShareXSCStreamHandler {
    fn new(callbacks: Arc<dyn StreamCallbacks>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(HandlerIvars { callbacks });
        // SAFETY: `NSObject::init` initializes the newly allocated subclass instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Live `SCStream` instance bundled with its delegate and dedicated serial dispatch queues.
pub struct CaptureStream {
    stream: SendObj,
    _handler: SendObj,
    _video_queue: DispatchRetained<DispatchQueue>,
    _audio_queue: Option<DispatchRetained<DispatchQueue>>,
    microphone: bool,
    started: bool,
}

// SAFETY: `DispatchRetained<DispatchQueue>` and `SendObj` are thread-safe Apple runtime handles.
unsafe impl Send for CaptureStream {}

impl CaptureStream {
    pub fn new(
        filter: &SendObj,
        config: &SendObj,
        captures_audio: bool,
        capture_microphone_via_sck: bool,
        callbacks: Arc<dyn StreamCallbacks>,
    ) -> Result<Self> {
        let cls = AnyClass::get(c"SCStream").ok_or_else(|| anyhow!("SCStream class unavailable."))?;
        let handler = ShareXSCStreamHandler::new(callbacks);
        let handler_obj: Retained<AnyObject> = handler.into();

        let stream: Option<Retained<AnyObject>> = unsafe {
            let alloc: *mut AnyObject = msg_send![cls, alloc];
            let raw: *mut AnyObject = msg_send![
                alloc,
                initWithFilter: filter.as_obj(),
                configuration: config.as_obj(),
                delegate: &*handler_obj
            ];
            Retained::from_raw(raw)
        };
        let stream = stream.ok_or_else(|| anyhow!("SCStream initWithFilter:configuration:delegate failed."))?;

        let video_queue = DispatchQueue::new("com.sharex.record.sck.video", DispatchQueueAttr::SERIAL);
        Self::add_output(&stream, &handler_obj, SC_STREAM_OUTPUT_TYPE_SCREEN, &video_queue)
            .context("attaching ScreenCaptureKit video output")?;

        let audio_queue = if captures_audio || capture_microphone_via_sck {
            let q = DispatchQueue::new("com.sharex.record.sck.audio", DispatchQueueAttr::SERIAL);
            if captures_audio {
                Self::add_output(&stream, &handler_obj, SC_STREAM_OUTPUT_TYPE_AUDIO, &q)
                    .context("attaching ScreenCaptureKit system audio output")?;
            }
            if capture_microphone_via_sck {
                Self::add_output(&stream, &handler_obj, SC_STREAM_OUTPUT_TYPE_MICROPHONE, &q)
                    .context("attaching ScreenCaptureKit microphone output")?;
            }
            Some(q)
        } else {
            None
        };

        Ok(Self {
            stream: SendObj(stream),
            _handler: SendObj(handler_obj),
            _video_queue: video_queue,
            _audio_queue: audio_queue,
            microphone: capture_microphone_via_sck,
            started: false,
        })
    }

    fn add_output(
        stream: &AnyObject,
        handler: &AnyObject,
        output_type: isize,
        queue: &DispatchQueue,
    ) -> Result<()> {
        let mut err: *mut NSError = std::ptr::null_mut();
        let ok: bool = unsafe {
            msg_send![
                stream,
                addStreamOutput: handler,
                type: output_type,
                sampleHandlerQueue: queue,
                error: &mut err
            ]
        };
        if ok {
            return Ok(());
        }
        let msg = if !err.is_null() {
            unsafe { (&*err).localizedDescription().to_string() }
        } else {
            format!("SCStream addStreamOutput failed for output type {output_type}.")
        };
        bail!("{msg}")
    }

    pub fn start(&mut self) -> Result<()> {
        if self.started {
            return Ok(());
        }
        let started = run_error_completion(|block| unsafe {
            let _: () = msg_send![self.stream.as_obj(), startCaptureWithCompletionHandler: block];
        });
        if self.microphone {
            // The microphone is the usual reason ScreenCaptureKit never answers (#1791).
            started.context(
                "starting ScreenCaptureKit capture (Microphone is on: check Microphone access for ShareX in \
                 System Settings > Privacy & Security > Microphone, or turn Microphone off)",
            )?;
        } else {
            started.context("starting ScreenCaptureKit capture")?;
        }
        self.started = true;
        Ok(())
    }

    pub fn update_content_filter(&self, filter: &SendObj) -> Result<()> {
        run_error_completion(|block| unsafe {
            let _: () = msg_send![
                self.stream.as_obj(),
                updateContentFilter: filter.as_obj(),
                completionHandler: block
            ];
        })
        .context("updating ScreenCaptureKit content filter")
    }

    pub fn update_configuration(&self, config: &SendObj) -> Result<()> {
        run_error_completion(|block| unsafe {
            let _: () = msg_send![
                self.stream.as_obj(),
                updateConfiguration: config.as_obj(),
                completionHandler: block
            ];
        })
        .context("updating ScreenCaptureKit stream configuration")
    }

    pub fn stop(&mut self) {
        if !self.started {
            return;
        }
        self.started = false;
        let _ = run_error_completion(|block| unsafe {
            let _: () = msg_send![self.stream.as_obj(), stopCaptureWithCompletionHandler: block];
        });
    }
}

impl Drop for CaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_error_completion(invoke: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let tx = Mutex::new(Some(tx));
    let block = RcBlock::new(move |error: *mut NSError| {
        let res = if error.is_null() {
            Ok(())
        } else {
            // SAFETY: `error` is a valid `NSError` provided by ScreenCaptureKit.
            Err(unsafe { (&*error).localizedDescription().to_string() })
        };
        if let Some(sender) = tx.lock().unwrap().take() {
            let _ = sender.send(res);
        }
    });
    invoke(&block);
    rx.recv_timeout(SCK_TIMEOUT)
        .map_err(|_| anyhow!("Timed out waiting for ScreenCaptureKit completion handler."))?
        .map_err(|e| anyhow!("{e}"))
}

/// A display's place in points and its size in pixels, `fallback` where CoreGraphics gives none.
fn display_info(display_id: u32, fallback: (u32, u32)) -> MacDisplayInfo {
    let bounds = CGDisplayBounds(display_id);
    // `CGDisplayPixelsWide`/`High` and `SCDisplay.width`/`height` report logical points on
    // scaled Retina modes (#1506); read hardware backing pixels from `CGDisplayMode`.
    let display_mode = CGDisplayCopyDisplayMode(display_id);
    let mode_pixel_width = CGDisplayMode::pixel_width(display_mode.as_deref()) as u32;
    let mode_pixel_height = CGDisplayMode::pixel_height(display_mode.as_deref()) as u32;
    let point_width = if bounds.size.width > 0.0 {
        bounds.size.width
    } else {
        fallback.0 as f64
    };
    let point_height = if bounds.size.height > 0.0 {
        bounds.size.height
    } else {
        fallback.1 as f64
    };
    let pixel_width = if mode_pixel_width > 0 {
        mode_pixel_width
    } else {
        let cg_width = CGDisplayPixelsWide(display_id) as u32;
        if cg_width > 0 {
            cg_width
        } else {
            fallback.0
        }
    };
    let pixel_height = if mode_pixel_height > 0 {
        mode_pixel_height
    } else {
        let cg_height = CGDisplayPixelsHigh(display_id) as u32;
        if cg_height > 0 {
            cg_height
        } else {
            fallback.1
        }
    };
    MacDisplayInfo {
        display_id,
        bounds_points: PointRect::new(
            bounds.origin.x,
            bounds.origin.y,
            point_width,
            point_height,
        ),
        pixel_width,
        pixel_height,
    }
}

/// The active displays in CoreGraphics' order, which FFmpeg numbers its `Capture screen` devices in; the main display is
/// the first.
pub(super) fn active_displays() -> Vec<MacDisplayInfo> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    // SAFETY: `ids` holds as many ids as the call is told, and `count` is writable.
    let result = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if result != CGError::Success {
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())].iter().map(|&id| display_info(id, (0, 0))).collect()
}
