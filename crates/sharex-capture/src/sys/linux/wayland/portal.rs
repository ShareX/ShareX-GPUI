//! Single-shot `org.freedesktop.portal.Screenshot` capture.
//!
//! Works on every desktop (including sandboxed KDE/GNOME and when `org.kde.KWin.ScreenShot2` is denied), as the last
//! rung of the Wayland capture ladder. Unlike xcap (which invokes the portal once per monitor), this captures the whole
//! desktop once and crops each monitor from that single image.

use crate::MonitorInfo;
use anyhow::{Context, Result, bail};
use ashpd::desktop::screenshot::Screenshot;
use image::{RgbaImage, imageops};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// Captures all `monitors` from one non-interactive `org.freedesktop.portal.Screenshot` call and crops each monitor
/// from the returned desktop image.
pub(crate) fn capture_monitors(monitors: &[MonitorInfo]) -> Result<Vec<RgbaImage>> {
    if monitors.is_empty() {
        return Ok(Vec::new());
    }
    read_screenshot(&request_screenshot()?, monitors)
}

/// Reads the file behind the portal's `uri`, deletes it and crops each monitor from it.
pub(crate) fn read_screenshot(uri: &str, monitors: &[MonitorInfo]) -> Result<Vec<RgbaImage>> {
    let path = file_uri_to_path(uri)?;
    let decoded = image::open(&path)
        .with_context(|| format!("failed to read portal screenshot at {}", path.display()))
        .map(|img| img.to_rgba8());
    remove_if_regular_file(&path);
    let desktop = decoded?;

    if desktop.width() == 0 || desktop.height() == 0 {
        bail!("portal screenshot returned an empty image");
    }
    if monitors.len() == 1 {
        return Ok(vec![desktop]);
    }
    crop_monitors(&desktop, monitors)
}

/// Whether the portal answered with a refusal, so asking it again would only prompt the user again. A denied permission
/// comes back as `Other`, not `Cancelled`, so any answer but success counts. So does an answer that can't be read, such
/// as a "yes" with no file address: the user may already have been asked.
pub(crate) fn refused(error: &anyhow::Error) -> bool {
    use ashpd::{Error, PortalError, zbus};
    matches!(
        error.downcast_ref::<Error>(),
        Some(
            Error::Response(_)
                | Error::Portal(PortalError::Cancelled(_) | PortalError::NotAllowed(_))
                // The ways zbus says a message did not hold what was expected. A failed call is another variant.
                | Error::Zbus(zbus::Error::Failure(_) | zbus::Error::IncorrectType | zbus::Error::SignatureMismatch(..))
        )
    )
}

/// Issues a single non-interactive screenshot portal request and returns the picture's URI. An error is a refusal
/// ([`refused`]) or a request that got no picture.
pub(crate) fn request_screenshot() -> Result<String> {
    let response = futures_lite::future::block_on(async {
        let request = Screenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await
            .context("org.freedesktop.portal.Screenshot request failed")?;
        request
            .response()
            .context("org.freedesktop.portal.Screenshot response failed")
    })?;
    Ok(response.uri().as_str().to_owned())
}

/// Parses a `file://` URI into a local filesystem path without extra dependencies.
///
/// Accepts only the `file://` scheme (case-insensitive) with an empty or `localhost` host, strips RFC 3986
/// query/fragment suffixes, percent-decodes raw bytes for Linux paths, and rejects NUL bytes or malformed escapes.
fn file_uri_to_path(uri: &str) -> Result<PathBuf> {
    const SCHEME: &str = "file://";
    let Some((prefix, after_scheme)) = uri.split_at_checked(SCHEME.len()) else {
        bail!("screenshot URI must use the file:// scheme");
    };
    if !prefix.eq_ignore_ascii_case(SCHEME) {
        bail!("screenshot URI must use the file:// scheme");
    }
    let without_fragment = after_scheme.split('#').next().unwrap_or(after_scheme);
    let without_query = without_fragment.split('?').next().unwrap_or(without_fragment);
    let Some((host, raw_path)) = without_query.split_once('/') else {
        bail!("screenshot URI is missing a path component");
    };
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        bail!("screenshot URI has unsupported host {host:?}");
    }
    let mut bytes = Vec::with_capacity(raw_path.len() + 1);
    bytes.push(b'/');
    percent_decode_into(raw_path.as_bytes(), &mut bytes)?;
    if bytes.len() <= 1 {
        bail!("screenshot URI path must not be root");
    }
    Ok(PathBuf::from(OsString::from_vec(bytes)))
}

fn percent_decode_into(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let mut i = 0;
    while i < input.len() {
        let byte = match input[i] {
            b'%' => {
                if i + 2 >= input.len() {
                    bail!("truncated percent-escape in screenshot URI");
                }
                let hi = hex_value(input[i + 1])
                    .context("invalid percent-escape in screenshot URI")?;
                let lo = hex_value(input[i + 2])
                    .context("invalid percent-escape in screenshot URI")?;
                i += 3;
                (hi << 4) | lo
            }
            other => {
                i += 1;
                other
            }
        };
        if byte == 0 {
            bail!("screenshot URI path contains a NUL byte");
        }
        out.push(byte);
    }
    Ok(())
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Deletes the temporary portal screenshot only if it is a regular file (never symlinks or directories), ignoring
/// removal errors.
fn remove_if_regular_file(path: &Path) {
    let is_regular = std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_file())
        .unwrap_or(false);
    if is_regular {
        let _ = std::fs::remove_file(path);
    }
}

/// Crops each monitor from a single full-desktop image.
///
/// Maps each monitor's `logical` rectangle relative to the logical bounding box onto `(desktop.width(), desktop.height())`
/// (falling back to `bounds` when any monitor's logical size is zero or non-finite). Edges are rounded independently
/// and clamped within the desktop image so adjacent monitors share exact boundaries without gaps or overlaps.
fn crop_monitors(desktop: &RgbaImage, monitors: &[MonitorInfo]) -> Result<Vec<RgbaImage>> {
    if monitors.is_empty() {
        return Ok(Vec::new());
    }
    let (img_w, img_h) = desktop.dimensions();
    if img_w == 0 || img_h == 0 {
        bail!("portal screenshot returned an empty image");
    }
    if monitors.len() == 1 {
        return Ok(vec![desktop.clone()]);
    }
    let crops = compute_crop_rects(img_w, img_h, monitors)?;
    Ok(crops
        .into_iter()
        .map(|(x, y, w, h)| imageops::crop_imm(desktop, x, y, w, h).to_image())
        .collect())
}

fn monitor_rects(monitors: &[MonitorInfo]) -> Vec<(f64, f64, f64, f64)> {
    let all_logical_valid = monitors.iter().all(|m| {
        let (x, y, w, h) = m.logical;
        x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
    });
    if all_logical_valid {
        monitors
            .iter()
            .map(|m| (m.logical.0 as f64, m.logical.1 as f64, m.logical.2 as f64, m.logical.3 as f64))
            .collect()
    } else {
        monitors
            .iter()
            .map(|m| (m.bounds.x as f64, m.bounds.y as f64, m.bounds.width as f64, m.bounds.height as f64))
            .collect()
    }
}

fn compute_crop_rects(img_w: u32, img_h: u32, monitors: &[MonitorInfo]) -> Result<Vec<(u32, u32, u32, u32)>> {
    let rects = monitor_rects(monitors);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y, w, h) in &rects {
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            bail!("monitor rectangle has invalid dimensions ({x}, {y}, {w}x{h})");
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    }
    let total_w = max_x - min_x;
    let total_h = max_y - min_y;
    if !total_w.is_finite() || !total_h.is_finite() || total_w <= 0.0 || total_h <= 0.0 {
        bail!("combined monitor layout has invalid dimensions ({total_w}x{total_h})");
    }
    let img_w_f = img_w as f64;
    let img_h_f = img_h as f64;
    // An image of something else (one monitor only) would put every crop in the wrong place without an error.
    let (kx, ky) = (img_w_f / total_w, img_h_f / total_h);
    if (kx - ky).abs() > ky * 0.01 {
        bail!("the portal's {img_w}x{img_h} image does not fit the {total_w}x{total_h} area of the monitors");
    }
    let mut out = Vec::with_capacity(rects.len());
    for (idx, &(x, y, w, h)) in rects.iter().enumerate() {
        let left = (((x - min_x) / total_w) * img_w_f).round().clamp(0.0, img_w_f) as u32;
        let right = (((x + w - min_x) / total_w) * img_w_f).round().clamp(0.0, img_w_f) as u32;
        let top = (((y - min_y) / total_h) * img_h_f).round().clamp(0.0, img_h_f) as u32;
        let bottom = (((y + h - min_y) / total_h) * img_h_f).round().clamp(0.0, img_h_f) as u32;
        if right <= left || bottom <= top {
            bail!(
                "cropped region for monitor {} ({}) is empty ({left},{top}..{right},{bottom})",
                idx,
                monitors[idx].name
            );
        }
        out.push((left, top, right - left, bottom - top));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelRect;
    use image::Rgba;

    fn monitor(name: &str, logical: (f32, f32, f32, f32), bounds: PixelRect, scale_factor: f32) -> MonitorInfo {
        MonitorInfo {
            name: name.into(),
            primary: false,
            bounds,
            scale_factor,
            logical,
            id: 0,
        }
    }

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    fn tagged_desktop(width: u32, height: u32, split_x: u32, split_y: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let r = if x < split_x { 10 } else { 200 };
            let g = if y < split_y { 20 } else { 180 };
            let b = ((x + y) % 251) as u8;
            Rgba([r, g, b, 255])
        })
    }

    #[test]
    fn file_uri_parses_local_and_encoded_paths() {
        assert_eq!(file_uri_to_path("file:///tmp/shot.png").unwrap(), PathBuf::from("/tmp/shot.png"));
        assert_eq!(file_uri_to_path("file://localhost/tmp/shot.png").unwrap(), PathBuf::from("/tmp/shot.png"));
        assert_eq!(file_uri_to_path("FILE://LOCALHOST/tmp/shot.png").unwrap(), PathBuf::from("/tmp/shot.png"));
        assert_eq!(
            file_uri_to_path("file:///tmp/my%20shot%20%C3%A9%20%E6%97%A5.png").unwrap(),
            PathBuf::from("/tmp/my shot é 日.png")
        );
        assert_eq!(file_uri_to_path("file:///tmp/shot.png?v=1#frag").unwrap(), PathBuf::from("/tmp/shot.png"));
    }

    #[test]
    fn file_uri_rejects_invalid_or_remote_uris() {
        for bad in [
            "",
            "/tmp/shot.png",
            "file:/tmp/shot.png",
            "http://example.com/tmp/x.png",
            "https://localhost/tmp/x.png",
            "file://evil/tmp/x.png",
            "file://user@localhost/tmp/x.png",
            "file://127.0.0.1/tmp/x.png",
            "file://",
            "file://localhost",
            "file:///",
            "file:///tmp/a%00b.png",
            "file:///tmp/a\0b.png",
            "file:///tmp/bad%2.png",
            "file:///tmp/bad%ZZ.png",
        ] {
            assert!(file_uri_to_path(bad).is_err(), "expected error for URI {bad:?}");
        }
    }

    #[test]
    fn a_yes_with_no_file_address_ends_the_capture() {
        use ashpd::zbus;
        let answer = zbus::Message::method_call("/", "Response")
            .build(&(0u32, std::collections::HashMap::<&str, zbus::Variant>::new()))
            .unwrap();
        let error = answer.body().deserialize::<ashpd::desktop::Response<Screenshot>>().unwrap_err();
        assert!(refused(&anyhow::Error::from(ashpd::Error::from(error)).context("portal")));
        assert!(!refused(&anyhow::anyhow!("no portal")));
    }

    #[test]
    fn crop_handles_empty_and_single_monitor_passthrough() {
        let desktop = tagged_desktop(300, 200, 150, 100);
        assert!(crop_monitors(&desktop, &[]).unwrap().is_empty());

        let single = [monitor("DP-1", (0.0, 0.0, 1920.0, 1080.0), rect(0, 0, 1920, 1080), 1.0)];
        let cropped = crop_monitors(&desktop, &single).unwrap();
        assert_eq!(cropped.len(), 1);
        assert_eq!(cropped[0], desktop);
    }

    #[test]
    fn crop_uniform_dpi_side_by_side() {
        let desktop = tagged_desktop(3840, 1080, 1920, 1080);
        let monitors = [
            monitor("DP-1", (0.0, 0.0, 1920.0, 1080.0), rect(0, 0, 1920, 1080), 1.0),
            monitor("DP-2", (1920.0, 0.0, 1920.0, 1080.0), rect(1920, 0, 1920, 1080), 1.0),
        ];
        let cropped = crop_monitors(&desktop, &monitors).unwrap();
        assert_eq!(cropped[0].dimensions(), (1920, 1080));
        assert_eq!(cropped[1].dimensions(), (1920, 1080));
        assert_eq!(cropped[0].get_pixel(0, 0)[0], 10);
        assert_eq!(cropped[0].get_pixel(1919, 1079)[0], 10);
        assert_eq!(cropped[1].get_pixel(0, 0)[0], 200);
        assert_eq!(cropped[1].get_pixel(1919, 1079)[0], 200);
    }

    /// Danipulok's layout (#120): laptop 2560x1440 at 1.35x (logical ~1896x1067) + external 2560x1440 at 1.0x.
    #[test]
    fn crop_danipulok_mixed_dpi_layout() {
        let monitors = [
            monitor("eDP-1", (0.0, 0.0, 1896.0, 1067.0), rect(0, 0, 2560, 1440), 1.35),
            monitor("DP-1", (1896.0, 0.0, 2560.0, 1440.0), rect(2560, 0, 3456, 1944), 1.35),
        ];

        // Compositor returns full workspace at max scale (1.35x): 6016 x 1944.
        let max_scale_desktop = tagged_desktop(6016, 1944, 2560, 1440);
        let cropped = crop_monitors(&max_scale_desktop, &monitors).unwrap();
        assert_eq!(cropped[0].dimensions(), (2560, 1440));
        assert_eq!(cropped[1].dimensions(), (3456, 1944));
        assert_eq!(cropped[0].get_pixel(2559, 1439)[0], 10);
        assert_eq!(cropped[0].get_pixel(2559, 1439)[1], 20);
        assert_eq!(cropped[1].get_pixel(0, 0)[0], 200);
        assert_eq!(cropped[1].get_pixel(0, 1943)[1], 180);

        // Compositor returns full workspace at logical resolution (1.0x): 4456 x 1440.
        let logical_desktop = tagged_desktop(4456, 1440, 1896, 1067);
        let cropped_logical = crop_monitors(&logical_desktop, &monitors).unwrap();
        assert_eq!(cropped_logical[0].dimensions(), (1896, 1067));
        assert_eq!(cropped_logical[1].dimensions(), (2560, 1440));
        assert_eq!(cropped_logical[0].get_pixel(1895, 1066)[0], 10);
        assert_eq!(cropped_logical[1].get_pixel(0, 0)[0], 200);
    }

    #[test]
    fn crop_handles_negative_origins_and_l_shaped_layout() {
        let monitors = [
            monitor("LEFT", (-1920.0, -200.0, 1920.0, 1080.0), rect(-1920, -200, 1920, 1080), 1.0),
            monitor("RIGHT", (0.0, 300.0, 2560.0, 1440.0), rect(0, 300, 2560, 1440), 1.0),
        ];
        // Bounding box: x in [-1920, 2560] (4480), y in [-200, 1740] (1940).
        let desktop = tagged_desktop(4480, 1940, 1920, 1080);
        let crops = compute_crop_rects(desktop.width(), desktop.height(), &monitors).unwrap();
        assert_eq!(crops, vec![(0, 0, 1920, 1080), (1920, 500, 2560, 1440)]);
        let cropped = crop_monitors(&desktop, &monitors).unwrap();
        assert_eq!(cropped[0].dimensions(), (1920, 1080));
        assert_eq!(cropped[1].dimensions(), (2560, 1440));
        assert_eq!(cropped[0].get_pixel(0, 0)[0], 10);
        assert_eq!(cropped[1].get_pixel(0, 0)[0], 200);
    }

    #[test]
    fn crop_falls_back_to_bounds_and_rejects_empty_regions() {
        let desktop = tagged_desktop(400, 200, 100, 200);
        let fallback_monitors = [
            monitor("A", (0.0, 0.0, 0.0, 0.0), rect(0, 0, 100, 200), 1.0),
            monitor("B", (0.0, 0.0, f32::NAN, 100.0), rect(100, 0, 300, 200), 1.0),
        ];
        let cropped = crop_monitors(&desktop, &fallback_monitors).unwrap();
        assert_eq!(cropped[0].dimensions(), (100, 200));
        assert_eq!(cropped[1].dimensions(), (300, 200));

        // An image of one monitor only is not stretched over both.
        assert!(crop_monitors(&tagged_desktop(100, 200, 50, 100), &fallback_monitors).is_err());

        // Empty desktop image is rejected.
        let empty = RgbaImage::new(0, 0);
        assert!(crop_monitors(&empty, &fallback_monitors).is_err());
        assert!(crop_monitors(&empty, &fallback_monitors[..1]).is_err());

        // Zero-sized monitor (even after fallback to bounds) is rejected.
        let zero = [
            monitor("A", (0.0, 0.0, 0.0, 0.0), rect(0, 0, 0, 100), 1.0),
            monitor("B", (0.0, 0.0, 0.0, 0.0), rect(0, 0, 100, 100), 1.0),
        ];
        assert!(crop_monitors(&desktop, &zero).is_err());

        // Monitor too narrow to occupy even 1 pixel is rejected rather than panicking.
        let tiny = [
            monitor("HUGE", (0.0, 0.0, 10_000.0, 100.0), rect(0, 0, 10_000, 100), 1.0),
            monitor("TINY", (10_000.0, 0.0, 1.0, 100.0), rect(10_000, 0, 1, 100), 1.0),
        ];
        assert!(crop_monitors(&tagged_desktop(100, 100, 50, 50), &tiny).is_err());
    }

    #[test]
    fn remove_if_regular_file_skips_symlinks_and_directories() {
        let dir = sharex_test_support::temp_dir("portal");

        let regular = dir.join("shot.png");
        std::fs::write(&regular, b"png").unwrap();

        let target = dir.join("target.png");
        std::fs::write(&target, b"keep").unwrap();
        let link = dir.join("link.png");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let subdir = dir.join("sub");
        std::fs::create_dir(&subdir).unwrap();

        remove_if_regular_file(&link);
        assert!(link.symlink_metadata().is_ok(), "symlink must not be unlinked");
        assert!(target.exists(), "symlink target must remain intact");

        remove_if_regular_file(&subdir);
        assert!(subdir.is_dir(), "directory must not be unlinked");

        remove_if_regular_file(&regular);
        assert!(!regular.exists(), "regular file should be deleted");
    }
}
