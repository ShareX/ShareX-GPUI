//! Reading what other programs put on the clipboard, safely (#883): the blocking reads run on dedicated threads that
//! are few and time-bound, and what they return is checked before it becomes an image.
//!
//! The clipboard's owner is another program. Over a Wayland pipe it can leave the data unfinished for good, hand over a
//! huge stream, a `0x0` bitmap, or a file list that names a network share or a pipe. None of that may freeze an
//! editor, starve GPUI's shared executor, or reach the decoder unchecked.

use std::io::{Cursor, Read};
use std::path::{Component, Path, Prefix};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// The longest a clipboard read is waited for; a read that takes longer gives no image.
pub const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// How many clipboard reader threads live at once. A read that never ends keeps its thread (and its place), so the
/// cap also stops a stuck owner from piling threads up: further reads give no image at once.
pub const MAX_READERS: usize = 2;
/// The most bytes read from a clipboard stream or an image file the clipboard lists: an uncompressed screenshot of a few
/// 4K monitors is 100 MB.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// The largest width or height of a clipboard image. A scrolling capture of a long page is tens of thousands of pixels
/// tall; [`MAX_ALLOC`] is what bounds the size.
pub const MAX_DIMENSION: u32 = 65_535;
/// The most memory a decoded clipboard image (or its bitmap) may take.
pub const MAX_ALLOC: u64 = 512 * 1024 * 1024;

/// The places for reader threads: at most `max` run at once.
pub struct ReaderGate {
    in_flight: AtomicUsize,
    max: usize,
}

/// A place taken in a [`ReaderGate`], given back when the reader thread ends (also by a panic).
struct ReaderSlot(Arc<ReaderGate>);

impl Drop for ReaderSlot {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ReaderGate {
    pub fn new(max: usize) -> Arc<Self> {
        Arc::new(ReaderGate { in_flight: AtomicUsize::new(0), max })
    }

    /// The process's gate, [`MAX_READERS`] places.
    fn global() -> &'static Arc<ReaderGate> {
        static GATE: OnceLock<Arc<ReaderGate>> = OnceLock::new();
        GATE.get_or_init(|| ReaderGate::new(MAX_READERS))
    }

    /// How many readers run now.
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    fn enter(self: &Arc<Self>) -> Option<ReaderSlot> {
        let mut now = self.in_flight.load(Ordering::Acquire);
        loop {
            if now >= self.max {
                return None;
            }
            match self.in_flight.compare_exchange_weak(now, now + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(ReaderSlot(self.clone())),
                Err(actual) => now = actual,
            }
        }
    }
}

/// Runs the blocking clipboard `read` on a thread of its own, for at most [`READ_TIMEOUT`], with the process's
/// [`MAX_READERS`] cap: the result, or `None` on a timeout, a panic, a full cap or a failed read.
pub async fn read_bounded<T: Send + 'static>(read: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    read_gated(ReaderGate::global(), READ_TIMEOUT, read).await
}

/// [`read_bounded`] with its own `gate` and `timeout`. Awaiting needs no executor of ours: the result comes through a
/// channel, and a second small thread sends `None` into it when the reader outlasts `timeout`.
pub async fn read_gated<T: Send + 'static>(gate: &Arc<ReaderGate>, timeout: Duration, read: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    let Some(slot) = gate.enter() else {
        log::warn!("Clipboard: {} reads are still running, this one is skipped", gate.max);
        return None;
    };
    let (sender, receiver) = async_channel::bounded::<Option<T>>(1);
    let (done_sender, done_receiver) = std::sync::mpsc::channel::<()>();
    let timeout_sender = sender.clone();
    let reader = std::thread::Builder::new().name("clipboard-read".into()).spawn(move || {
        // Dropped when the read ends, after its result is sent: the watchdog sees that and sends nothing.
        let _slot = slot;
        let _done = done_sender;
        let _ = sender.send_blocking(read());
    });
    if reader.is_err() {
        return None;
    }
    let watchdog = std::thread::Builder::new().name("clipboard-read-timeout".into()).spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = done_receiver.recv_timeout(timeout) {
            log::warn!("Clipboard: a read took longer than {timeout:?}, its result is dropped");
            let _ = timeout_sender.try_send(None);
        }
    });
    if watchdog.is_err() {
        // Without a watchdog the wait could never end; the reader's own result is not waited for.
        return None;
    }
    receiver.recv().await.ok().flatten()
}

/// The system clipboard's image (straight RGBA), if it holds one: on Windows ShareX reads it itself, since arboard misreads
/// some bitmaps; elsewhere arboard's, else on Wayland the one in a format arboard can't read. It blocks while the clipboard's owner transfers the data (a Wayland owner that keeps the pipe open stalls
/// it), so it runs only on a reader thread ([`read_image`]). A bitmap of no or an absurd size is no image.
pub fn image_blocking() -> Option<image::RgbaImage> {
    #[cfg(target_os = "windows")]
    return crate::sys::clipboard_image_windows();
    #[cfg(target_os = "macos")]
    if let Some(image) = crate::clipboard::read_image_by_mime() {
        return Some(image);
    }
    #[cfg(not(target_os = "windows"))]
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_image().ok())
        .and_then(|i| rgba_from_raw(i.width, i.height, i.bytes.into_owned()))
        .or_else(crate::clipboard::read_image_by_mime)
}

/// [`image_blocking`] through [`read_bounded`], so it blocks neither the UI thread nor one of GPUI's executor's
/// threads; `None` on a timeout.
pub async fn read_image() -> Option<image::RgbaImage> {
    read_bounded(image_blocking).await
}

/// Reads at most `max` bytes of `reader`, and `None` when there are more (rejected, not cut short) or the read fails.
pub fn read_capped(reader: impl Read, max: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

/// A clipboard bitmap (arboard's `ImageData`) as an image, when its size is sane: a width and a height of
/// `1..=`[`MAX_DIMENSION`], the bytes at most [`MAX_ALLOC`] and exactly width by height by 4.
pub fn rgba_from_raw(width: usize, height: usize, bytes: Vec<u8>) -> Option<image::RgbaImage> {
    let (w, h) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if !(1..=MAX_DIMENSION).contains(&w) || !(1..=MAX_DIMENSION).contains(&h) {
        return None;
    }
    let expected = u64::from(w) * u64::from(h) * 4;
    if expected > MAX_ALLOC || bytes.len() as u64 != expected {
        return None;
    }
    image::RgbaImage::from_raw(w, h, bytes)
}

pub(crate) fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// Decodes clipboard bytes with the size limits ([`MAX_DIMENSION`], [`MAX_ALLOC`]), upright and in sRGB as an image file is
/// loaded; `None` for bytes that are no image, are over [`MAX_BYTES`], or declare too large a picture.
pub fn decode_limited(bytes: &[u8]) -> Option<image::RgbaImage> {
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits());
    sharex_imaging::decode_oriented(reader, true).ok()
}

/// Whether `path` is local: a path on a Windows network share (`\\server\share`, `\\?\UNC\...`) or a device
/// namespace path (`\\.\...`) is not, since opening one sends the user's credentials to that server or touches a
/// device. Only Windows parses those prefixes.
pub fn path_is_local(path: &Path) -> bool {
    !path.components().any(|c| matches!(c, Component::Prefix(p) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..))))
}

/// Whether a clipboard file list's `path` may be opened as an image: local, and a regular file (not a pipe or a
/// device, which would block the open or never end) of at most [`MAX_BYTES`]. Nothing is opened to find out.
pub fn clipboard_file_is_readable(path: &Path) -> bool {
    path_is_local(path) && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
}

/// Whether a clipboard read started for `target` at request number `started` still has a place to land: no newer
/// request began (`now`) and the editor's target (the active document, or "a new one") is the same.
pub fn is_current<T: PartialEq>(started: u64, now: u64, target_started: &T, target_now: &T) -> bool {
    started == now && target_started == target_now
}

/// Whether the editor's own copy is what the system clipboard still holds: the signature read after the copy when
/// there is one, else (the read timed out or failed) the signature of the copy's own pixels, worked out locally.
pub fn own_copy_matches<S: PartialEq>(recorded: Option<S>, local: impl FnOnce() -> S, system: &S) -> bool {
    match recorded {
        Some(recorded) => recorded == *system,
        None => local() == *system,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::task::{Context, Poll, Wake, Waker};

    /// A minimal `block_on`: the channel wakes the parked test thread.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let mut future = std::pin::pin!(future);
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park();
        }
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting");
    }

    #[test]
    fn a_read_gives_its_result_and_frees_its_place() {
        let gate = ReaderGate::new(1);
        assert_eq!(block_on(read_gated(&gate, Duration::from_secs(5), || Some(7))), Some(7));
        assert_eq!(block_on(read_gated(&gate, Duration::from_secs(5), || None::<u8>)), None);
        wait_until(|| gate.in_flight() == 0);
    }

    #[test]
    fn a_read_that_outlasts_the_timeout_gives_none_and_keeps_its_place_until_it_ends() {
        let gate = ReaderGate::new(2);
        let (release, held) = mpsc::channel::<()>();
        let started = std::time::Instant::now();
        let result = block_on(read_gated(&gate, Duration::from_millis(50), move || {
            let _ = held.recv();
            Some(1)
        }));
        assert_eq!(result, None);
        assert!(started.elapsed() < Duration::from_secs(4));
        // The stuck thread still holds its place.
        assert_eq!(gate.in_flight(), 1);
        drop(release);
        wait_until(|| gate.in_flight() == 0);
    }

    #[test]
    fn a_full_gate_refuses_at_once_and_a_freed_place_is_reused() {
        let gate = ReaderGate::new(2);
        let (release, held) = mpsc::channel::<()>();
        let held = Arc::new(std::sync::Mutex::new(held));
        let mut stuck = Vec::new();
        for _ in 0..2 {
            let held = held.clone();
            let gate = gate.clone();
            stuck.push(std::thread::spawn(move || {
                block_on(read_gated(&gate, Duration::from_secs(30), move || {
                    let _ = held.lock().unwrap().recv();
                    Some(1)
                }))
            }));
        }
        wait_until(|| gate.in_flight() == 2);
        let ran = Arc::new(AtomicUsize::new(0));
        let ran2 = ran.clone();
        // No place: it answers None at once without running the closure.
        assert_eq!(
            block_on(read_gated(&gate, Duration::from_secs(30), move || {
                ran2.fetch_add(1, Ordering::SeqCst);
                Some(9)
            })),
            None
        );
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert_eq!(gate.in_flight(), 2);
        drop(release);
        for t in stuck {
            let _ = t.join();
        }
        wait_until(|| gate.in_flight() == 0);
        assert_eq!(block_on(read_gated(&gate, Duration::from_secs(5), || Some(3))), Some(3));
    }

    #[test]
    fn a_panicking_read_gives_its_place_back() {
        let gate = ReaderGate::new(1);
        assert_eq!(block_on(read_gated(&gate, Duration::from_secs(5), || -> Option<u8> { panic!("the read failed") })), None);
        wait_until(|| gate.in_flight() == 0);
    }

    #[test]
    fn a_stream_over_the_cap_is_rejected_not_cut() {
        assert_eq!(read_capped(Cursor::new(vec![1u8; 10]), 10), Some(vec![1u8; 10]));
        assert_eq!(read_capped(Cursor::new(vec![1u8; 11]), 10), None);
        assert_eq!(read_capped(std::io::repeat(0).take(1 << 20), 1000), None);
        assert_eq!(read_capped(Cursor::new(Vec::new()), 10), Some(Vec::new()));
    }

    #[test]
    fn a_bitmap_needs_a_sane_size_and_its_exact_bytes() {
        assert!(rgba_from_raw(2, 3, vec![0; 24]).is_some());
        assert!(rgba_from_raw(0, 0, Vec::new()).is_none());
        assert!(rgba_from_raw(0, 5, Vec::new()).is_none());
        assert!(rgba_from_raw(5, 0, Vec::new()).is_none());
        assert!(rgba_from_raw(2, 3, vec![0; 23]).is_none());
        assert!(rgba_from_raw(2, 3, vec![0; 25]).is_none());
        // A long scrolling capture.
        assert!(rgba_from_raw(8, 40_000, vec![0; 8 * 40_000 * 4]).is_some());
        assert!(rgba_from_raw(MAX_DIMENSION as usize + 1, 1, vec![0; (MAX_DIMENSION as usize + 1) * 4]).is_none());
        assert!(rgba_from_raw(1, MAX_DIMENSION as usize + 1, vec![0; (MAX_DIMENSION as usize + 1) * 4]).is_none());
        assert!(rgba_from_raw(usize::MAX, 1, Vec::new()).is_none());
        assert!(rgba_from_raw(u32::MAX as usize + 1, 1, Vec::new()).is_none());
        // Within the dimensions but over the byte cap: 16384 x 16384 x 4 is 1 GiB.
        assert!(rgba_from_raw(MAX_DIMENSION as usize, MAX_DIMENSION as usize, Vec::new()).is_none());
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::new(width, height).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn clipboard_bytes_decode_within_the_limits() {
        let decoded = decode_limited(&png(4, 2)).unwrap();
        assert_eq!(decoded.dimensions(), (4, 2));
        assert!(decode_limited(b"not an image").is_none());
        assert!(decode_limited(&[]).is_none());
        // Over the limit: the width is refused from the header, before any pixels are allocated.
        assert!(decode_limited(&png(MAX_DIMENSION + 1, 1)).is_none());
    }

    /// A photo beside text, or a Mac's screenshot, is as it is when its file is opened.
    #[test]
    fn clipboard_bytes_are_turned_and_in_srgb() {
        use image::ImageEncoder;
        let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        // TIFF data with nothing but the orientation 6: a quarter turn.
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        encoder.set_icc_profile(profile).unwrap();
        encoder.set_exif_metadata(exif).unwrap();
        encoder.write_image(&[200, 100, 50].repeat(2), 2, 1, image::ExtendedColorType::Rgb8).unwrap();
        let decoded = decode_limited(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (1, 2));
        assert!(decoded.get_pixel(0, 0)[0] > 205, "{:?}", decoded.get_pixel(0, 0));
    }

    #[test]
    fn a_local_file_is_read_and_other_paths_are_not() {
        let dir = crate::test_support::temp_dir("clipboard-read");
        let file = dir.join("a.png");
        std::fs::write(&file, png(3, 3)).unwrap();
        assert!(clipboard_file_is_readable(&file));
        // A folder and a missing file.
        assert!(!clipboard_file_is_readable(&dir));
        assert!(!clipboard_file_is_readable(&dir.join("missing.png")));
    }

    #[cfg(unix)]
    #[test]
    fn a_device_or_pipe_is_not_opened() {
        assert!(!clipboard_file_is_readable(Path::new("/dev/null")));
        let fifo = sharex_test_support::temp_path("clipboard-fifo.png");
        let path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: `path` is a valid C string.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        // Not opened (an open for reading would block forever with no writer).
        assert!(!clipboard_file_is_readable(&fifo));
    }

    #[test]
    fn plain_paths_are_local_everywhere() {
        assert!(path_is_local(Path::new("/home/a/b.png")));
        assert!(path_is_local(Path::new("relative/b.png")));
    }

    #[cfg(windows)]
    #[test]
    fn network_shares_and_devices_are_not_local() {
        for bad in [r"\\server\share\a.png", r"\\?\UNC\server\share\a.png", r"\\.\pipe\a", r"\\.\C:\a.png"] {
            assert!(!path_is_local(Path::new(bad)), "{bad}");
        }
        for good in [r"C:\a\b.png", r"\\?\C:\a\b.png", r"a\b.png"] {
            assert!(path_is_local(Path::new(good)), "{good}");
        }
    }

    #[test]
    fn a_result_lands_only_for_the_same_request_and_target() {
        assert!(is_current(3, 3, &Some(7u64), &Some(7)));
        assert!(is_current(3, 3, &None::<u64>, &None));
        // A newer request began.
        assert!(!is_current(3, 4, &Some(7u64), &Some(7)));
        // The active document changed, closed, or one opened where there was none.
        assert!(!is_current(3, 3, &Some(7u64), &Some(8)));
        assert!(!is_current(3, 3, &Some(7u64), &None));
        assert!(!is_current(3, 3, &None, &Some(7u64)));
    }

    #[test]
    fn our_copy_is_matched_by_the_recorded_signature_or_else_the_local_one() {
        assert!(own_copy_matches(Some(5u64), || panic!("worked out though recorded"), &5));
        assert!(!own_copy_matches(Some(5u64), || 9, &9));
        // The read after the copy timed out: the copy's own pixels' signature decides.
        assert!(own_copy_matches(None, || 9u64, &9));
        assert!(!own_copy_matches(None, || 9u64, &5));
    }
}
