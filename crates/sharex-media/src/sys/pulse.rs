//! Sound output on Linux through PulseAudio's client library (`libpulse.so.0`), which PipeWire desktops serve too
//! (`pipewire-pulse`). The library is opened at run time, so ShareX starts and plays pictures without it; the video is
//! then silent.
//!
//! The stream runs on a main loop of its own that the sound thread turns (the simple API runs one on a thread of its own),
//! without that API's interpolated timing (#1745): libpulse's smoother counts wall time from the stream's start as
//! played until the server has played more than the output's latency, so on an output that takes 2 s (a latency
//! offset, Bluetooth, AirPlay) the sound counted as heard 0.1 s after the first write, about 2 s before it was. The
//! server's own timing is right from its first report, so what was heard is worked out from that here
//! ([`heard_from`]).

use std::ffi::{CString, c_char, c_int, c_long, c_void};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;
const PA_SAMPLE_FLOAT32LE: c_int = 5;
const PA_CONTEXT_READY: c_int = 4;
const PA_CONTEXT_FAILED: c_int = 5;
const PA_CONTEXT_TERMINATED: c_int = 6;
const PA_STREAM_READY: c_int = 2;
const PA_STREAM_FAILED: c_int = 3;
const PA_STREAM_TERMINATED: c_int = 4;
/// The simple API's flags less `PA_STREAM_INTERPOLATE_TIMING` (0x2).
const PA_STREAM_ADJUST_LATENCY: c_int = 0x2000;
const PA_STREAM_AUTO_TIMING_UPDATE: c_int = 0x8;
const PA_SEEK_RELATIVE: c_int = 0;
/// The longest the server's last report is carried forward by the wall clock. libpulse asks for a new one at least
/// every 1.5 s; past this the server is taken to have stalled.
const MAX_EXTRAPOLATION: f64 = 2.0;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

// `pa_timing_info` starts with a `struct timeval` of two `long`s: true on 64-bit Linux, which is all ShareX builds for.
// A 32-bit build (where a 64-bit `time_t` would move every field after it) doesn't build.
const _: () = assert!(size_of::<c_long>() == 8);

#[repr(C)]
struct Timeval {
    sec: c_long,
    usec: c_long,
}

/// `pa_timing_info`, as `pulse/def.h` declares it.
#[repr(C)]
struct TimingInfo {
    timestamp: Timeval,
    synchronized_clocks: c_int,
    sink_usec: u64,
    source_usec: u64,
    transport_usec: u64,
    playing: c_int,
    write_index_corrupt: c_int,
    write_index: i64,
    read_index_corrupt: c_int,
    read_index: i64,
    configured_sink_usec: u64,
    configured_source_usec: u64,
    since_underrun: i64,
}

type Ptr = *mut c_void;

struct Lib {
    mainloop_new: unsafe extern "C" fn() -> Ptr,
    mainloop_get_api: unsafe extern "C" fn(m: Ptr) -> Ptr,
    mainloop_iterate: unsafe extern "C" fn(m: Ptr, block: c_int, retval: *mut c_int) -> c_int,
    mainloop_free: unsafe extern "C" fn(m: Ptr),
    context_new: unsafe extern "C" fn(api: Ptr, name: *const c_char) -> Ptr,
    context_connect: unsafe extern "C" fn(c: Ptr, server: *const c_char, flags: c_int, api: *const c_void) -> c_int,
    context_get_state: unsafe extern "C" fn(c: Ptr) -> c_int,
    context_errno: unsafe extern "C" fn(c: Ptr) -> c_int,
    context_disconnect: unsafe extern "C" fn(c: Ptr),
    context_unref: unsafe extern "C" fn(c: Ptr),
    stream_new: unsafe extern "C" fn(c: Ptr, name: *const c_char, ss: *const SampleSpec, map: *const c_void) -> Ptr,
    stream_connect_playback:
        unsafe extern "C" fn(s: Ptr, dev: *const c_char, attr: *const BufferAttr, flags: c_int, volume: *const c_void, sync: Ptr) -> c_int,
    stream_get_state: unsafe extern "C" fn(s: Ptr) -> c_int,
    stream_writable_size: unsafe extern "C" fn(s: Ptr) -> usize,
    stream_write: unsafe extern "C" fn(s: Ptr, data: *const c_void, bytes: usize, free_cb: *const c_void, offset: i64, seek: c_int) -> c_int,
    stream_get_timing_info: unsafe extern "C" fn(s: Ptr) -> *const TimingInfo,
    stream_disconnect: unsafe extern "C" fn(s: Ptr) -> c_int,
    stream_unref: unsafe extern "C" fn(s: Ptr),
}

#[expect(clippy::missing_transmute_annotations, reason = "each symbol becomes the type its `Lib` field declares")]
fn lib() -> Option<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: dlopen and dlsym with NUL-terminated names; each symbol is cast to the type libpulse declares for it,
        // and the library stays loaded for the life of the process.
        unsafe {
            let handle = dlopen(c"libpulse.so.0".as_ptr(), RTLD_NOW);
            if handle.is_null() {
                log::info!("libpulse.so.0 is not installed: videos play without sound");
                return None;
            }
            macro_rules! sym {
                ($name:literal) => {{
                    let p = dlsym(handle, concat!($name, "\0").as_ptr().cast());
                    if p.is_null() {
                        log::info!("libpulse.so.0 has no {}: videos play without sound", $name);
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, _>(p)
                }};
            }
            Some(Lib {
                mainloop_new: sym!("pa_mainloop_new"),
                mainloop_get_api: sym!("pa_mainloop_get_api"),
                mainloop_iterate: sym!("pa_mainloop_iterate"),
                mainloop_free: sym!("pa_mainloop_free"),
                context_new: sym!("pa_context_new"),
                context_connect: sym!("pa_context_connect"),
                context_get_state: sym!("pa_context_get_state"),
                context_errno: sym!("pa_context_errno"),
                context_disconnect: sym!("pa_context_disconnect"),
                context_unref: sym!("pa_context_unref"),
                stream_new: sym!("pa_stream_new"),
                stream_connect_playback: sym!("pa_stream_connect_playback"),
                stream_get_state: sym!("pa_stream_get_state"),
                stream_writable_size: sym!("pa_stream_writable_size"),
                stream_write: sym!("pa_stream_write"),
                stream_get_timing_info: sym!("pa_stream_get_timing_info"),
                stream_disconnect: sym!("pa_stream_disconnect"),
                stream_unref: sym!("pa_stream_unref"),
            })
        }
    })
    .as_ref()
}

/// What the server last reported about the stream, in seconds of sound.
#[derive(Clone, Copy, Debug)]
struct Timing {
    /// How much sound the server has taken from the stream (its read index).
    read: f64,
    /// How long a sample takes from there until it is heard: the output's latency.
    sink: f64,
    /// Whether the server was playing the stream: only then does the read index move on between reports.
    playing: bool,
    /// When it wasn't: how long it had had nothing to play (what it had taken is still on its way to be heard), or
    /// `None` when it has never played the stream.
    dry: Option<f64>,
    /// How long ago the server reported.
    age: f64,
}

/// Seconds of sound heard: what the server had taken, carried forward by the time since it said so while it plays (or,
/// once it ran dry, up to what it had taken), less the output's latency; never more than was `written`. Negative until
/// the first sample is heard, by how long that takes, so the time until a sample written now is heard (`written` less
/// this) holds before the sound starts too. `None` for a report that makes no sense.
fn heard_from(t: Timing, written: f64) -> Option<f64> {
    let age = if t.age.is_finite() { t.age.clamp(0.0, MAX_EXTRAPOLATION) } else { 0.0 };
    let heard = match t.dry {
        _ if t.playing => t.read + age - t.sink,
        // The stream ran dry: the output goes on playing what the server had taken, and no more. (PulseAudio also stops
        // a stream while it moves to another output; the next report, which libpulse asks for at once, corrects that.)
        Some(dry) if t.read > 0.0 && dry.is_finite() && dry >= 0.0 => (t.read - t.sink + dry + age).min(t.read),
        _ => t.read - t.sink,
    };
    (heard.is_finite() && t.sink >= 0.0).then(|| heard.min(written))
}

/// A playback stream of interleaved 32-bit float samples.
pub(crate) struct Output {
    lib: &'static Lib,
    mainloop: Ptr,
    context: Ptr,
    stream: Ptr,
    bytes_per_second: f64,
    frame: usize,
    written: u64,
    /// What [`heard_from`] made of the server's last report, once there is one.
    heard: Option<f64>,
}

// SAFETY: the main loop, its context and its stream are used by one thread at a time, and only through `Output`, which
// that thread owns.
unsafe impl Send for Output {}

impl Output {
    /// A stream on the default device, or `None` when there is no PulseAudio (or PipeWire) server to play on.
    /// `buffer` is how much sound the server holds ahead, in seconds: it is also how late the sound is.
    pub(crate) fn open(rate: u32, channels: u8, buffer: f64, stream_name: &str) -> Option<Output> {
        let lib = lib()?;
        // SAFETY: a new main loop; `out` frees whatever was made if a later step fails.
        let mainloop = unsafe { (lib.mainloop_new)() };
        if mainloop.is_null() {
            return None;
        }
        let frame = channels as usize * 4;
        let mut out = Output {
            lib,
            mainloop,
            context: std::ptr::null_mut(),
            stream: std::ptr::null_mut(),
            bytes_per_second: rate as f64 * frame as f64,
            frame,
            written: 0,
            heard: None,
        };
        let spec = SampleSpec { format: PA_SAMPLE_FLOAT32LE, rate, channels };
        let target = ((rate as f64 * frame as f64 * buffer) as u32).max(4096);
        let attr = BufferAttr { maxlength: u32::MAX, tlength: target, prebuf: u32::MAX, minreq: u32::MAX, fragsize: u32::MAX };
        let name = CString::new(stream_name).unwrap_or_default();
        // SAFETY: every pointer is valid for its call or null where libpulse allows it; the context and stream are
        // kept in `out` as soon as they exist, so its drop releases them.
        unsafe {
            out.context = (lib.context_new)((lib.mainloop_get_api)(mainloop), c"ShareX".as_ptr());
            if out.context.is_null() || (lib.context_connect)(out.context, std::ptr::null(), 0, std::ptr::null()) < 0 {
                out.log_failure("connecting");
                return None;
            }
            if !out.wait_until(|lib, o| match (lib.context_get_state)(o.context) {
                PA_CONTEXT_READY => Some(true),
                PA_CONTEXT_FAILED | PA_CONTEXT_TERMINATED => Some(false),
                _ => None,
            }) {
                out.log_failure("connecting");
                return None;
            }
            out.stream = (lib.stream_new)(out.context, name.as_ptr(), &spec, std::ptr::null());
            let flags = PA_STREAM_ADJUST_LATENCY | PA_STREAM_AUTO_TIMING_UPDATE;
            if out.stream.is_null()
                || (lib.stream_connect_playback)(out.stream, std::ptr::null(), &attr, flags, std::ptr::null(), std::ptr::null_mut()) < 0
                || !out.wait_until(|_, o| o.stream_state())
            {
                out.log_failure("opening a stream");
                return None;
            }
        }
        Some(out)
    }

    fn log_failure(&self, doing: &str) {
        // SAFETY: a live context, or none.
        let error = if self.context.is_null() { -1 } else { unsafe { (self.lib.context_errno)(self.context) } };
        log::info!("no PulseAudio server to play sound on ({doing}: error {error}): the video plays without sound");
    }

    /// Whether the stream is ready (`Some(true)`), gone (`Some(false)`) or still connecting.
    fn stream_state(&self) -> Option<bool> {
        // SAFETY: a live stream.
        match unsafe { (self.lib.stream_get_state)(self.stream) } {
            PA_STREAM_READY => Some(true),
            PA_STREAM_FAILED | PA_STREAM_TERMINATED => Some(false),
            _ => None,
        }
    }

    /// Turns the main loop, waiting for events, until `done` answers.
    fn wait_until(&mut self, done: impl Fn(&Lib, &Output) -> Option<bool>) -> bool {
        loop {
            if let Some(answer) = done(self.lib, self) {
                return answer;
            }
            // SAFETY: the main loop is live and turned by this thread only.
            if unsafe { (self.lib.mainloop_iterate)(self.mainloop, 1, std::ptr::null_mut()) } < 0 {
                return false;
            }
        }
    }

    /// Handles whatever the server sent meanwhile (its timing reports among them), without waiting.
    fn dispatch(&mut self) {
        for _ in 0..64 {
            // SAFETY: as in `wait_until`.
            if unsafe { (self.lib.mainloop_iterate)(self.mainloop, 0, std::ptr::null_mut()) } <= 0 {
                break;
            }
        }
    }

    /// Plays `samples`, blocking while the server's buffer is full. False when the stream broke.
    pub(crate) fn write(&mut self, samples: &[f32]) -> bool {
        let mut bytes: &[u8] = as_bytes(samples);
        while !bytes.is_empty() {
            if self.stream_state() != Some(true) {
                return false;
            }
            // SAFETY: a live stream.
            let room = unsafe { (self.lib.stream_writable_size)(self.stream) };
            if room == usize::MAX {
                return false;
            }
            let n = room.min(bytes.len()) / self.frame * self.frame;
            if n == 0 {
                // SAFETY: as in `wait_until`; the server's request for more wakes it.
                if unsafe { (self.lib.mainloop_iterate)(self.mainloop, 1, std::ptr::null_mut()) } < 0 {
                    return false;
                }
                continue;
            }
            // SAFETY: `bytes` is valid for `n` bytes; without a free callback libpulse copies them.
            if unsafe { (self.lib.stream_write)(self.stream, bytes.as_ptr().cast(), n, std::ptr::null(), 0, PA_SEEK_RELATIVE) } < 0 {
                return false;
            }
            self.written += n as u64;
            bytes = &bytes[n..];
        }
        self.dispatch();
        true
    }

    /// Seconds between a sample written now and when it is heard: what was written and isn't heard yet, and before the
    /// first sample is heard, how long that takes too.
    pub(crate) fn latency(&mut self) -> f64 {
        self.dispatch();
        let written = self.written as f64 / self.bytes_per_second;
        // SAFETY: a live stream; the report stays valid until the main loop is turned again, and it is used before that.
        let report = unsafe { (self.lib.stream_get_timing_info)(self.stream).as_ref() };
        if let Some(i) = report
            && i.read_index_corrupt == 0
        {
            let reported = i.timestamp.sec as f64 + i.timestamp.usec as f64 / 1_000_000.0;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(reported, |d| d.as_secs_f64());
            let timing = Timing {
                read: i.read_index.max(0) as f64 / self.bytes_per_second,
                sink: i.sink_usec as f64 / 1_000_000.0,
                playing: i.playing != 0,
                dry: (i.since_underrun >= 0).then(|| i.since_underrun as f64 / self.bytes_per_second),
                age: now - reported,
            };
            self.heard = heard_from(timing, written).or(self.heard);
        }
        (written - self.heard.unwrap_or(0.0).min(written)).max(0.0)
    }
}

/// The bytes of `samples`.
fn as_bytes(samples: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding and u8 has no alignment, so the same memory read as bytes is valid for its length.
    unsafe { std::slice::from_raw_parts(samples.as_ptr().cast(), std::mem::size_of_val(samples)) }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: each is live or null and released once; disconnecting the stream drops what it had not played yet.
        unsafe {
            if !self.stream.is_null() {
                (self.lib.stream_disconnect)(self.stream);
                (self.lib.stream_unref)(self.stream);
            }
            if !self.context.is_null() {
                (self.lib.context_disconnect)(self.context);
                (self.lib.context_unref)(self.context);
            }
            (self.lib.mainloop_free)(self.mainloop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(read: f64, sink: f64, playing: bool, age: f64, written: f64) -> f64 {
        heard_from(Timing { read, sink, playing, dry: None, age }, written).unwrap()
    }

    fn timing(read: f64, sink: f64, age: f64) -> Timing {
        Timing { read, sink, playing: true, dry: None, age }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn nothing_is_heard_before_the_outputs_latency() {
        // A 2 s output (#1745): the server has taken 1.3 s, none of it heard yet; the first sample is 0.72 s away.
        assert!(close(heard(1.3, 2.02, true, 0.0, 1.4), -0.72));
        // Half a second after that report it is 0.22 s away...
        assert!(close(heard(1.3, 2.02, true, 0.5, 1.9), -0.22));
        // ...and from about 2.02 s after the server started taking sound, it is heard.
        assert!(close(heard(1.3, 2.02, true, 0.9, 2.2), 0.18));
        assert!(close(heard(2.6, 2.02, true, 0.0, 2.7), 0.58));
    }

    #[test]
    fn before_the_server_starts_the_whole_latency_is_ahead() {
        // The buffer is filling and the server hasn't started: a sample written now is heard after what is queued and
        // the output's latency, however long ago the server said so.
        assert!(close(heard(0.0, 4.02, false, 1.0, 0.1), -4.02));
        assert!(close(0.1 - heard(0.0, 4.02, false, 1.0, 0.1), 4.12));
    }

    #[test]
    fn a_low_latency_output_is_heard_at_once() {
        assert!(close(heard(0.05, 0.03, true, 0.0, 0.15), 0.02));
        assert!(close(heard(0.05, 0.03, true, 0.04, 0.17), 0.06));
    }

    #[test]
    fn the_report_is_carried_forward_only_while_playing() {
        assert!(close(heard(0.5, 0.03, false, 1.0, 0.6), 0.47));
        // A clock that went back counts as no time; a stalled server as at most a couple of seconds.
        assert!(close(heard(0.5, 0.03, true, -3.0, 0.6), 0.47));
        assert!(close(heard(10.0, 0.03, true, 60.0, 100.0), 10.0 + MAX_EXTRAPOLATION - 0.03));
    }

    #[test]
    fn a_stream_that_ran_dry_is_heard_to_its_end() {
        // A 2 s output: the server took 3 s, then had nothing to play for 0.5 s. What it took goes on being heard.
        let dry = |dry: f64, age: f64| heard_from(Timing { read: 3.0, sink: 2.0, playing: false, dry: Some(dry), age }, 3.0).unwrap();
        assert!(close(dry(0.5, 0.0), 1.5));
        assert!(close(dry(0.5, 0.3), 1.8));
        // ...until all of it is heard, and no further.
        assert!(close(dry(1.9, 0.5), 3.0));
        // Nothing taken yet (the buffer is filling): the whole latency is still ahead, whatever the server says.
        assert!(close(heard_from(Timing { read: 0.0, sink: 2.0, playing: false, dry: Some(5.0), age: 1.0 }, 0.1).unwrap(), -2.0));
        let nonsense = Timing { read: 3.0, sink: 2.0, playing: false, dry: Some(f64::NAN), age: 0.0 };
        assert!(close(heard_from(nonsense, 3.0).unwrap(), 1.0));
    }

    #[test]
    fn what_was_not_written_is_not_heard() {
        // The stream ran dry: the server's clock runs on, but only what was written can be heard.
        assert!(close(heard(3.0, 0.03, true, 1.0, 3.0), 3.0));
    }

    #[test]
    fn nonsense_is_no_report() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(heard_from(timing(bad, 0.03, 0.0), 1.0), None, "{bad}");
            assert_eq!(heard_from(timing(0.5, bad, 0.0), 1.0), None, "{bad}");
            assert!(close(heard(0.5, 0.03, true, bad, 1.0), 0.47), "{bad}");
        }
        assert_eq!(heard_from(timing(0.5, -1.0, 0.0), 1.0), None);
    }
}
