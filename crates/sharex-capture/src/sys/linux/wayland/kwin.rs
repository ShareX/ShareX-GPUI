//! `org.kde.KWin.ScreenShot2` over D-Bus: the whole workspace in one request, with or without the cursor. KDE only.
//! KWin authorizes a caller whose `.desktop` file lists the interface in `X-KDE-DBUS-Restricted-Interfaces`, and a
//! sandbox cannot reach it at all.
//!
//! KWin replies with the image's size and format first and writes the pixels to our pipe afterwards, from another
//! thread of its own. The pipe is far smaller than a frame, so it is drained while the call is still going on.

use crate::{MonitorInfo, PixelRect};
use anyhow::{Context as _, anyhow, bail, ensure};
use ashpd::zbus::{self, Fd, Variant};
use image::RgbaImage;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read as _};
use std::os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd};
use std::time::{Duration, Instant};

/// The most bytes one frame may be: 256 MiB, two 8K monitors side by side.
const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;
/// How long KWin has to reply to the call.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the call and the pixels may take together.
const PIPE_TIMEOUT: Duration = Duration::from_secs(10);

// `QImage::Format` values, from Qt's `qimage.h`.
const RGB32: u64 = 4;
const ARGB32: u64 = 5;
const ARGB32_PREMULTIPLIED: u64 = 6;
const RGBX8888: u64 = 16;
const RGBA8888: u64 = 17;
const RGBA8888_PREMULTIPLIED: u64 = 18;
const BGR30: u64 = 19;
const A2BGR30_PREMULTIPLIED: u64 = 20;
const RGB30: u64 = 21;
const A2RGB30_PREMULTIPLIED: u64 = 22;

/// The `a{sv}` KWin replies with.
type Results<'a> = HashMap<String, Variant<'a>>;

/// Whether this is a KDE session: `XDG_CURRENT_DESKTOP` names KDE, or `KDE_FULL_SESSION` is set.
pub(crate) fn is_kde_session() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    kde_session(&desktop, std::env::var_os("KDE_FULL_SESSION").is_some())
}

fn kde_session(desktop: &str, full_session: bool) -> bool {
    full_session || desktop.to_ascii_lowercase().contains("kde")
}

/// Every monitor's pixels, in the order of `monitors`, from one capture of the workspace. `monitors` must be all of
/// the session's monitors, with the geometry [`crate::sys::linux::geometry::apply_wayland`] gives them: they are
/// placed on the image relative to the box around them. Blocks for up to [`PIPE_TIMEOUT`].
pub(crate) fn capture_monitors(monitors: &[MonitorInfo], include_cursor: bool) -> anyhow::Result<Vec<RgbaImage>> {
    ensure!(!ashpd::is_sandboxed(), "KWin ScreenShot2 cannot be reached from a sandbox");
    ensure!(is_kde_session(), "KWin ScreenShot2 needs a KDE session");
    ensure!(!monitors.is_empty(), "no monitors to capture");
    let (image, scale) = capture_workspace(include_cursor)?;
    crop_monitors(&image, scale, monitors)
}

/// The workspace at its native resolution, and KWin's scale for it when it sends one.
fn capture_workspace(include_cursor: bool) -> anyhow::Result<(RgbaImage, Option<f64>)> {
    let (read, write) = pipe()?;
    let reader = std::thread::Builder::new()
        .name("kwin-screenshot-pipe".into())
        .spawn(move || drain(read, MAX_FRAME_BYTES, PIPE_TIMEOUT))
        .context("starting the thread that reads KWin's pipe")?;
    // `call` owns the write end and closes it on return, so only KWin's copy keeps the reader from its end of file.
    // On an error the reader is left to finish by itself, within its deadline.
    let layout = futures_lite::future::block_on(call(write, include_cursor))?;
    let data = reader.join().map_err(|_| anyhow!("the thread reading KWin's pipe panicked"))??;
    Ok((decode(&layout, &data)?, layout.scale))
}

async fn call(write: OwnedFd, include_cursor: bool) -> anyhow::Result<Layout> {
    let connection = zbus::connection::Builder::session()
        .method_timeout(CALL_TIMEOUT)
        .build()
        .await
        .context("connecting to the session bus")?;
    let options: HashMap<&str, Variant<'_>> = HashMap::from([
        ("include-cursor", Variant::from(include_cursor)),
        ("native-resolution", Variant::from(true)),
        // KWin leaves the caller's own windows out unless told not to; every other backend captures ShareX's too.
        ("hide-caller-windows", Variant::from(false)),
    ]);
    let reply = connection
        .call_method(
            Some("org.kde.KWin"),
            "/org/kde/KWin/ScreenShot2",
            Some("org.kde.KWin.ScreenShot2"),
            "CaptureWorkspace",
            &(options, Fd::from(write.as_fd())),
        )
        .await
        .context("KWin ScreenShot2.CaptureWorkspace failed")?;
    let body = reply.body();
    let results: Results<'_> = body.deserialize().context("reading KWin's reply")?;
    Layout::parse(&results)
}

/// Whether KWin lets this program use ScreenShot2, asked without capturing anything: it checks the caller before it
/// looks for the screen, and no screen has an empty name.
pub(super) async fn authorized() -> anyhow::Result<bool> {
    let connection = zbus::connection::Builder::session().method_timeout(Duration::from_secs(2)).build().await.context("connecting to the session bus")?;
    let null = std::fs::OpenOptions::new().write(true).open("/dev/null").context("opening /dev/null")?;
    let options: HashMap<&str, Variant<'_>> = HashMap::new();
    let reply = connection
        .call_method(Some("org.kde.KWin"), "/org/kde/KWin/ScreenShot2", Some("org.kde.KWin.ScreenShot2"), "CaptureScreen", &("", options, Fd::from(null.as_fd())))
        .await;
    match reply {
        Ok(_) => Ok(true),
        Err(zbus::Error::MethodError(name, ..)) if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" => bail!("KWin is not on the session bus"),
        Err(zbus::Error::MethodError(name, ..)) => Ok(name.as_str() != "org.kde.KWin.ScreenShot2.Error.NoAuthorized"),
        Err(e) => Err(e).context("asking KWin"),
    }
}

/// A close-on-exec pipe as (read end, write end).
fn pipe() -> anyhow::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error()).context("creating a pipe for KWin");
    }
    // SAFETY: pipe2 succeeded, so both are open descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Everything written to the pipe, up to its end of file; an error past `cap` bytes or after `timeout`.
fn drain(read: OwnedFd, cap: usize, timeout: Duration) -> anyhow::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut pipe = File::from(read);
    let mut data = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "KWin did not finish writing the screenshot within {timeout:?}");
        let mut poll = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd, and the count says one.
        let ready = unsafe { libc::poll(&mut poll, 1, left.as_millis().clamp(1, i32::MAX as u128) as i32) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("waiting for KWin's screenshot");
        }
        if ready == 0 {
            continue;
        }
        match pipe.read(&mut chunk) {
            Ok(0) => return Ok(data),
            Ok(n) => {
                ensure!(n <= cap - data.len(), "KWin's screenshot is larger than {cap} bytes");
                data.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e).context("reading KWin's screenshot"),
        }
    }
}

/// How the bytes in the pipe are laid out, checked against [`MAX_FRAME_BYTES`].
#[derive(Debug, PartialEq)]
struct Layout {
    width: u32,
    height: u32,
    stride: usize,
    bytes: usize,
    format: u64,
    scale: Option<f64>,
}

impl Layout {
    fn parse(results: &Results<'_>) -> anyhow::Result<Self> {
        if let Some(kind) = results.get("type") {
            ensure!(matches!(kind, Variant::Str(s) if s.as_str() == "raw"), "KWin sent an image type that is not raw");
        }
        let number = |key: &str| -> anyhow::Result<u64> {
            let value = results.get(key).with_context(|| format!("KWin's reply has no {key}"))?;
            let number = match *value {
                Variant::U8(n) => Some(n.into()),
                Variant::U16(n) => Some(n.into()),
                Variant::U32(n) => Some(n.into()),
                Variant::U64(n) => Some(n),
                Variant::I16(n) => u64::try_from(n).ok(),
                Variant::I32(n) => u64::try_from(n).ok(),
                Variant::I64(n) => u64::try_from(n).ok(),
                _ => None,
            };
            number.with_context(|| format!("KWin's {key} is not a whole number of zero or more"))
        };
        let (width, height, stride, format) = (number("width")?, number("height")?, number("stride")?, number("format")?);
        ensure!(width > 0 && height > 0, "KWin sent an empty image ({width}x{height})");
        ensure!(width.checked_mul(4).is_some_and(|row| stride >= row), "KWin's stride {stride} is too small for width {width}");
        let bytes = stride
            .checked_mul(height)
            .filter(|&n| n <= MAX_FRAME_BYTES as u64)
            .with_context(|| format!("KWin's image ({width}x{height}, stride {stride}) is too large"))?;
        let scale = match results.get("scale") {
            Some(&Variant::F64(s)) if s.is_finite() && s > 0.0 => Some(s),
            _ => None,
        };
        // All fit: stride is at least four times the width, and stride times height is within the cap.
        Ok(Self { width: width as u32, height: height as u32, stride: stride as usize, bytes: bytes as usize, format, scale })
    }
}

/// The pipe's bytes as straight-alpha RGBA.
fn decode(layout: &Layout, data: &[u8]) -> anyhow::Result<RgbaImage> {
    ensure!(data.len() == layout.bytes, "KWin sent {} bytes of a {}-byte image", data.len(), layout.bytes);
    let convert: fn([u8; 4]) -> [u8; 4] = match layout.format {
        // The 32-bit formats are one native-endian word; on little-endian that is B, G, R, A in memory.
        RGB32 => |[b, g, r, _]| [r, g, b, 255],
        ARGB32 => |[b, g, r, a]| [r, g, b, a],
        ARGB32_PREMULTIPLIED => |[b, g, r, a]| straight([r, g, b, a]),
        RGBX8888 => |[r, g, b, _]| [r, g, b, 255],
        RGBA8888 => |p| p,
        RGBA8888_PREMULTIPLIED => straight,
        BGR30 => |p| deep(p, false, false),
        A2BGR30_PREMULTIPLIED => |p| deep(p, false, true),
        RGB30 => |p| deep(p, true, false),
        A2RGB30_PREMULTIPLIED => |p| deep(p, true, true),
        other => bail!("KWin sent QImage format {other}, which is not supported"),
    };
    let row = layout.width as usize * 4;
    let mut out = vec![0; row * layout.height as usize];
    out.par_chunks_exact_mut(row).zip(data.par_chunks_exact(layout.stride)).for_each(|(out, line)| {
        for (out, &pixel) in out.as_chunks_mut::<4>().0.iter_mut().zip(line.as_chunks::<4>().0) {
            *out = convert(pixel);
        }
    });
    RgbaImage::from_raw(layout.width, layout.height, out).context("KWin's image size does not fit its pixels")
}

/// A premultiplied RGBA pixel with straight alpha.
fn straight([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 0 || a == 255 {
        return [r, g, b, a];
    }
    let channel = |c: u8| crate::sys::unpremultiply_channel(c.into(), a.into());
    [channel(r), channel(g), channel(b), a]
}

/// A 10-bit pixel as 8-bit RGBA. The word is two bits of alpha, then red, green, blue from the top (`RGB30`), or blue,
/// green, red (`BGR30`, `red_high` false). Without `alpha` the top two bits are unused.
fn deep(pixel: [u8; 4], red_high: bool, alpha: bool) -> [u8; 4] {
    let word = u32::from_le_bytes(pixel);
    let (high, middle, low) = ((word >> 20) & 0x3ff, (word >> 10) & 0x3ff, word & 0x3ff);
    let (r, b) = if red_high { (high, low) } else { (low, high) };
    let a = if alpha { (word >> 30) * 341 } else { 1023 };
    let channel = |c: u32| {
        // Straight 10-bit first, so the division by alpha keeps the extra bits.
        let c = if a == 0 || a == 1023 { c } else { ((c * 1023 + a / 2) / a).min(1023) };
        ((c * 255 + 511) / 1023) as u8
    };
    [channel(r), channel(middle), channel(b), ((a * 255 + 511) / 1023) as u8]
}

/// Cuts each monitor out of the workspace image. KWin draws the whole workspace at one scale, so a monitor's place is
/// its logical rectangle, from the workspace's corner (which may be negative), times the image's size over the
/// workspace's.
fn crop_monitors(image: &RgbaImage, scale: Option<f64>, monitors: &[MonitorInfo]) -> anyhow::Result<Vec<RgbaImage>> {
    let logical_known = monitors.iter().all(|m| {
        let (x, y, w, h) = m.logical;
        x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
    });
    // One unit for all of them: the logical rectangles, or the bounds where any of those is missing.
    let rects: Vec<[f64; 4]> = monitors
        .iter()
        .map(|m| {
            if logical_known {
                let (x, y, w, h) = m.logical;
                [x.into(), y.into(), w.into(), h.into()]
            } else {
                let PixelRect { x, y, width, height } = m.bounds;
                [x.into(), y.into(), width.into(), height.into()]
            }
        })
        .collect();
    let left = rects.iter().map(|r| r[0]).fold(f64::INFINITY, f64::min);
    let top = rects.iter().map(|r| r[1]).fold(f64::INFINITY, f64::min);
    let width = rects.iter().map(|r| r[0] + r[2]).fold(f64::NEG_INFINITY, f64::max) - left;
    let height = rects.iter().map(|r| r[1] + r[3]).fold(f64::NEG_INFINITY, f64::max) - top;
    ensure!(width > 0.0 && height > 0.0, "the monitors cover no area");
    let (kx, ky) = (image.width() as f64 / width, image.height() as f64 / height);
    // A list that is not the whole workspace would put every crop in the wrong place without an error.
    let differs = |a: f64, b: f64| (a - b).abs() > b * 0.01;
    ensure!(
        !differs(kx, ky) && !(logical_known && scale.is_some_and(|s| differs(kx, s))),
        "KWin's {}x{} image (scale {scale:?}) does not fit the {width}x{height} area of the monitors",
        image.width(),
        image.height(),
    );
    monitors
        .iter()
        .zip(rects)
        .map(|(monitor, [x, y, w, h])| {
            let (x0, y0) = (((x - left) * kx).round(), ((y - top) * ky).round());
            let (x1, y1) = (((x + w - left) * kx).round(), ((y + h - top) * ky).round());
            // Within rounding of the bounds is the bounds' own size, which is what the desktop holds.
            let snap = |size: f64, bound: u32| if (size - f64::from(bound)).abs() <= 2.0 { bound } else { size as u32 };
            let x0 = (x0 as u32).min(image.width());
            let y0 = (y0 as u32).min(image.height());
            let w = snap(x1 - f64::from(x0), monitor.bounds.width).min(image.width() - x0);
            let h = snap(y1 - f64::from(y0), monitor.bounds.height).min(image.height() - y0);
            ensure!(w > 0 && h > 0, "monitor {} is outside KWin's image", monitor.name);
            Ok(image::imageops::crop_imm(image, x0, y0, w, h).to_image())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn results(width: u32, height: u32, stride: u32, format: u32) -> Results<'static> {
        [("width", width), ("height", height), ("stride", stride), ("format", format)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), Variant::U32(v)))
            .collect()
    }

    /// Two rows of one pixel, each followed by four bytes of padding.
    fn decode_two(format: u64, a: [u8; 4], b: [u8; 4]) -> [[u8; 4]; 2] {
        let data = [a, [9; 4], b, [9; 4]].concat();
        let image = decode(&Layout::parse(&results(1, 2, 8, format as u32)).unwrap(), &data).unwrap();
        [image.get_pixel(0, 0).0, image.get_pixel(0, 1).0]
    }

    #[test]
    fn decodes_the_8_bit_formats_past_their_stride_padding() {
        let (p, q) = ([10, 20, 30, 128], [0, 0, 0, 0]);
        assert_eq!(decode_two(RGB32, p, q), [[30, 20, 10, 255], [0, 0, 0, 255]]);
        assert_eq!(decode_two(ARGB32, p, q), [[30, 20, 10, 128], q]);
        assert_eq!(decode_two(ARGB32_PREMULTIPLIED, p, q), [[60, 40, 20, 128], q]);
        assert_eq!(decode_two(RGBX8888, p, q), [[10, 20, 30, 255], [0, 0, 0, 255]]);
        assert_eq!(decode_two(RGBA8888, p, q), [p, q]);
        assert_eq!(decode_two(RGBA8888_PREMULTIPLIED, p, q), [[20, 40, 60, 128], q]);
    }

    #[test]
    fn decodes_the_10_bit_formats() {
        let word = |a: u32, high: u32, middle: u32, low: u32| ((a << 30) | (high << 20) | (middle << 10) | low).to_le_bytes();
        let p = word(0, 1023, 512, 0);
        assert_eq!(decode_two(RGB30, p, p)[0], [255, 128, 0, 255]);
        assert_eq!(decode_two(BGR30, p, p)[0], [0, 128, 255, 255]);
        // Alpha 2 of 3 (682 of 1023): a channel of 341 is half of straight.
        let half = word(2, 682, 341, 0);
        assert_eq!(decode_two(A2RGB30_PREMULTIPLIED, half, word(0, 0, 0, 0)), [[255, 128, 0, 170], [0, 0, 0, 0]]);
        assert_eq!(decode_two(A2BGR30_PREMULTIPLIED, half, half)[0], [0, 128, 255, 170]);
    }

    #[test]
    fn rejects_bad_metadata_formats_and_lengths() {
        for (width, height, stride) in [(0, 1, 4), (1, 0, 4), (2, 1, 7), (8192, 8193, 32768), (u32::MAX, u32::MAX, u32::MAX)] {
            assert!(Layout::parse(&results(width, height, stride, 4)).is_err(), "{width}x{height} stride {stride}");
        }
        let mut missing = results(1, 1, 4, 4);
        missing.remove("stride");
        assert!(Layout::parse(&missing).is_err());
        // An unauthorized caller without a process id gets an empty reply.
        assert!(Layout::parse(&Results::new()).is_err());
        let mut jpeg = results(1, 1, 4, 4);
        jpeg.insert("type".into(), Variant::from("jpeg"));
        assert!(Layout::parse(&jpeg).is_err());
        let layout = Layout::parse(&results(2, 2, 8, 4)).unwrap();
        assert!(decode(&layout, &[0; 15]).is_err(), "truncated");
        assert!(decode(&layout, &[0; 17]).is_err(), "too long");
        assert!(decode(&Layout::parse(&results(1, 1, 4, 13)).unwrap(), &[0; 4]).is_err(), "unsupported format");
    }

    #[test]
    fn reads_signed_numbers_and_the_scale() {
        let mut map = results(1, 1, 4, 4);
        map.insert("width".into(), Variant::I32(1));
        map.insert("height".into(), Variant::I64(1));
        map.insert("scale".into(), Variant::F64(1.35));
        assert_eq!(Layout::parse(&map).unwrap(), Layout { width: 1, height: 1, stride: 4, bytes: 4, format: 4, scale: Some(1.35) });
        map.insert("width".into(), Variant::I32(-1));
        assert!(Layout::parse(&map).is_err());
    }

    #[test]
    fn drains_a_frame_larger_than_the_pipe_while_it_is_written() {
        let (read, write) = pipe().unwrap();
        let reader = std::thread::spawn(move || drain(read, 1 << 20, Duration::from_secs(5)));
        let sent: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8).collect();
        File::from(write).write_all(&sent).unwrap();
        assert_eq!(reader.join().unwrap().unwrap(), sent);
    }

    #[test]
    fn the_drain_stops_at_its_cap_and_its_deadline() {
        let (read, write) = pipe().unwrap();
        let reader = std::thread::spawn(move || drain(read, 1000, Duration::from_secs(5)));
        // The reader may close the pipe before all of this is written.
        let _ = File::from(write).write_all(&[0; 1001]);
        assert!(reader.join().unwrap().is_err());
        // A write end that stays open: no end of file.
        let (read, _write) = pipe().unwrap();
        assert!(drain(read, 1000, Duration::from_millis(20)).is_err());
    }

    fn monitor(name: &str, logical: (f32, f32, f32, f32), bounds: (i32, i32, u32, u32)) -> MonitorInfo {
        let (x, y, width, height) = bounds;
        MonitorInfo { id: 0, name: name.into(), primary: false, bounds: PixelRect { x, y, width, height }, scale_factor: 1.35, logical }
    }

    /// An image whose every pixel says where it is.
    fn positions(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let ([a, b], [c, d]) = ((x as u16).to_le_bytes(), (y as u16).to_le_bytes());
            image::Rgba([a, b, c, d])
        })
    }

    fn placed(image: &RgbaImage) -> (u32, u32, u32, u32) {
        let [a, b, c, d] = image.get_pixel(0, 0).0;
        (u16::from_le_bytes([a, b]).into(), u16::from_le_bytes([c, d]).into(), image.width(), image.height())
    }

    fn crops(image: (u32, u32), scale: f64, monitors: &[MonitorInfo]) -> Vec<(u32, u32, u32, u32)> {
        crop_monitors(&positions(image.0, image.1), Some(scale), monitors).unwrap().iter().map(placed).collect()
    }

    /// Issue #120: a 2560x1440 laptop at 1.35 and a 2560x1440 monitor at 1.0 to its right.
    #[test]
    fn crops_the_reporters_mixed_scales() {
        let monitors = [
            monitor("eDP-1", (0.0, 0.0, 1896.0, 1067.0), (0, 0, 2560, 1440)),
            monitor("DP-1", (1896.0, 0.0, 2560.0, 1440.0), (2560, 0, 3456, 1944)),
        ];
        assert_eq!(crops((6016, 1944), 1.35, &monitors), [(0, 0, 2560, 1440), (2560, 0, 3456, 1944)]);
        // An image a pixel short is clamped, not overrun.
        assert_eq!(crops((6015, 1944), 1.35, &monitors)[1], (2559, 0, 3456, 1944));
    }

    #[test]
    fn crops_from_a_negative_corner() {
        let monitors = [
            monitor("left", (-1920.0, -200.0, 1920.0, 1080.0), (-1920, -200, 1920, 1080)),
            monitor("main", (0.0, 0.0, 2560.0, 1440.0), (0, 0, 2560, 1440)),
        ];
        assert_eq!(crops((4480, 1640), 1.0, &monitors), [(0, 0, 1920, 1080), (1920, 200, 2560, 1440)]);
    }

    #[test]
    fn crops_by_bounds_without_logical_rectangles() {
        let monitors = [monitor("a", (0.0, 0.0, 0.0, 0.0), (0, 0, 100, 50)), monitor("b", (0.0, 0.0, 0.0, 0.0), (100, 0, 100, 50))];
        assert_eq!(crops((200, 50), 1.0, &monitors), [(0, 0, 100, 50), (100, 0, 100, 50)]);
    }

    #[test]
    fn refuses_a_monitor_list_that_is_not_the_whole_workspace() {
        let one = [monitor("DP-1", (1896.0, 0.0, 2560.0, 1440.0), (2560, 0, 3456, 1944))];
        assert!(crop_monitors(&positions(6016, 1944), Some(1.35), &one).is_err());
    }

    #[test]
    fn knows_a_kde_session() {
        assert!(kde_session("KDE", false));
        assert!(kde_session("plasma:kde", false));
        assert!(kde_session("", true));
        assert!(!kde_session("GNOME", false));
    }

    /// The D-Bus round trip, against a real KWin that trusts the test binary or a stand-in on a private bus.
    #[test]
    #[ignore = "needs org.kde.KWin on the session bus"]
    fn captures_the_workspace_over_dbus() {
        let (image, scale) = capture_workspace(true).unwrap();
        println!("{}x{} scale {scale:?} first pixel {:?}", image.width(), image.height(), image.get_pixel(0, 0).0);
    }
}
