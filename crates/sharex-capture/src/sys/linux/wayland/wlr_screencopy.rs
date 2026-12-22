//! `wlr-screencopy-unstable-v1`: capture on wlroots compositors and Hyprland, through libwayshot (the version xcap
//! already builds for its own last rung).
//!
//! xcap on Wayland asks GNOME Shell, then the desktop portal (which on wlroots runs a screenshot tool that writes a PNG
//! that xcap decodes), and only then screencopy: about 600 ms for one 4K output. Grabbing each output here straight
//! into shared memory takes under 100 ms. The monitor list still comes from xcap ([`crate::monitors`]), so the frames
//! must fit it: each output is matched to an xcap monitor and its upright frame must be the monitor's size (to a
//! couple of pixels, which xcap loses to integer division at fractional scales). Anything unexpected (a protocol
//! missing, an unmatched output, a padded stride, a flipped 90/270 transform) returns an error and the caller takes
//! the xcap path, so this rung can only make a capture faster, never different.
//!
//! Known gap: libwayshot ignores the frame's `flags` event, so a compositor that sends the frame upside down
//! (`y_invert`) would give an upside-down screenshot. xcap's own wlroots rung has the same gap; the wlroots compositors
//! and Hyprland send shared memory frames upright. libwayshot also waits for the compositor without a timeout, so
//! [`super::super::direct_capture`] runs this on a thread with a deadline.
//!
//! The connection is not kept between captures: connecting takes under a millisecond, and a new one per capture
//! needs no hotplug or threading handling.

use crate::MonitorInfo;
use anyhow::{Context, Result, bail, ensure};
use image::{DynamicImage, RgbaImage};
use libwayshot_xcap::WayshotConnection;
use libwayshot_xcap::output::OutputInfo;
use libwayshot_xcap::reexport::Transform;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle};

/// The frames of every monitor, in the order of the monitor list, and where their outputs are in the compositor's
/// logical layout.
pub(crate) struct Frames {
    pub images: Vec<RgbaImage>,
    /// Each monitor's output in logical layout coordinates `(x, y, width, height)`, after its transform.
    pub logical: Vec<(f64, f64, f64, f64)>,
}

/// How far the upright frame may differ from the xcap monitor size: xcap truncates `physical / scale`, so multiplying
/// back by the scale can miss by a pixel or two (2560 at 1.5 is 1706 logical, 2559 back).
const SIZE_TOLERANCE: u32 = 2;

/// Grabs every monitor of `monitors` (from xcap) directly, with the cursor drawn in by the compositor when
/// `include_cursor` is set (`overlay_cursor`, #1594). Errors mean "use xcap instead".
pub(crate) fn capture(monitors: &[MonitorInfo], include_cursor: bool) -> Result<Frames> {
    let conn = Connection::connect_to_env().context("no Wayland display")?;
    capture_from_connection(conn, monitors, include_cursor)
}

/// [`capture`] on a connection the caller made, so a test can use a compositor's socket without the environment.
pub(crate) fn capture_from_connection(conn: Connection, monitors: &[MonitorInfo], include_cursor: bool) -> Result<Frames> {
    check_globals(&conn)?;
    let wayshot = WayshotConnection::from_connection(conn).context("listing Wayland outputs")?;
    let outputs = wayshot.get_all_outputs();
    let monitor_names: Vec<&str> = monitors.iter().map(|m| m.name.as_str()).collect();
    let output_names: Vec<&str> = outputs.iter().map(|o| o.name.as_str()).collect();
    let order = match_outputs(&monitor_names, &output_names).with_context(|| format!("the Wayland outputs {output_names:?} do not match the monitors {monitor_names:?}"))?;
    let mut frames = Frames { images: Vec::with_capacity(monitors.len()), logical: Vec::with_capacity(monitors.len()) };
    for (monitor, &index) in monitors.iter().zip(&order) {
        let output = &outputs[index];
        let image = capture_output(&wayshot, output, include_cursor)?;
        let r = &output.logical_region.inner;
        // An output below the desktop grid's scale has fewer pixels than its bounds; it is the same output when the
        // logical rectangles agree, and the composition resizes it.
        let same_output = monitor.logical == (r.position.x as f32, r.position.y as f32, r.size.width as f32, r.size.height as f32);
        ensure!(
            image.width() > 0 && image.height() > 0 && (same_output || size_matches(image.dimensions(), (monitor.bounds.width, monitor.bounds.height))),
            "{}: frame {:?} does not fit the monitor {}x{}",
            monitor.name,
            image.dimensions(),
            monitor.bounds.width,
            monitor.bounds.height
        );
        frames.logical.push((r.position.x as f64, r.position.y as f64, r.size.width as f64, r.size.height as f64));
        frames.images.push(image);
    }
    Ok(frames)
}

/// One output's frame, upright, as opaque RGBA.
fn capture_output(wayshot: &WayshotConnection, output: &OutputInfo, include_cursor: bool) -> Result<RgbaImage> {
    let Some(rotation) = rotation(output.transform) else { bail!("{}: unsupported transform {:?}", output.name, output.transform) };
    let copies = wayshot.capture_frame_copies(&[(output.clone(), None)], include_cursor).with_context(|| format!("capturing {}", output.name))?;
    let (copy, _guard, _) = copies.into_iter().next().context("no frame")?;
    let format = copy.frame_format;
    let bytes_per_pixel = match copy.frame_color_type {
        image::ColorType::Rgb8 => 3,
        image::ColorType::Rgba8 => 4,
        other => bail!("unexpected color type {other:?}"),
    };
    // libwayshot builds the image from the buffer as if rows were packed; a padded stride would shear it.
    ensure!(format.stride == format.size.width * bytes_per_pixel, "{}: padded stride {} for width {}", output.name, format.stride, format.size.width);
    let mut image = DynamicImage::try_from(&copy).context("reading the frame")?.into_rgba8();
    drop(copy);
    // The X formats (Xrgb8888 and the like) leave the unused byte as the compositor had it, which is not always 255.
    for pixel in image.pixels_mut() {
        pixel.0[3] = 255;
    }
    Ok(rotate(image, rotation))
}

/// What a frame needs to stand upright. Frames come in the output's own (landscape) orientation; the transform says
/// how the compositor turns the desktop onto it, and the frame is turned back the way libwayshot does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rotation {
    None,
    Clockwise90,
    Clockwise180,
    Clockwise270,
    FlipHorizontal,
    FlipVertical,
}

/// The rotation for a transform; `None` for the flipped 90 and 270 transforms, where the order of flip and rotation
/// differs between tools, so those take the xcap path.
fn rotation(transform: Transform) -> Option<Rotation> {
    match transform {
        Transform::Normal => Some(Rotation::None),
        Transform::_90 => Some(Rotation::Clockwise90),
        Transform::_180 => Some(Rotation::Clockwise180),
        Transform::_270 => Some(Rotation::Clockwise270),
        Transform::Flipped => Some(Rotation::FlipHorizontal),
        // A horizontal flip and 180 degrees, in either order.
        Transform::Flipped180 => Some(Rotation::FlipVertical),
        _ => None,
    }
}

fn rotate(image: RgbaImage, rotation: Rotation) -> RgbaImage {
    use image::imageops;
    match rotation {
        Rotation::None => image,
        Rotation::Clockwise90 => imageops::rotate90(&image),
        Rotation::Clockwise180 => imageops::rotate180(&image),
        Rotation::Clockwise270 => imageops::rotate270(&image),
        Rotation::FlipHorizontal => imageops::flip_horizontal(&image),
        Rotation::FlipVertical => imageops::flip_vertical(&image),
    }
}

/// Whether an upright frame of `frame` pixels can stand for a monitor xcap measured as `bounds` pixels.
fn size_matches(frame: (u32, u32), bounds: (u32, u32)) -> bool {
    frame.0 > 0 && frame.1 > 0 && frame.0.abs_diff(bounds.0) <= SIZE_TOLERANCE && frame.1.abs_diff(bounds.1) <= SIZE_TOLERANCE
}

/// For each monitor, the index of its output: the only one when both lists have one entry (Xwayland may name it
/// differently), else the output of the same name. `None` when a monitor has no output or two share one.
pub(crate) fn match_outputs(monitors: &[&str], outputs: &[&str]) -> Option<Vec<usize>> {
    if monitors.is_empty() {
        return None;
    }
    if monitors.len() == 1 && outputs.len() == 1 {
        return Some(vec![0]);
    }
    let order: Vec<usize> = monitors.iter().map(|name| outputs.iter().position(|o| !name.is_empty() && o == name)).collect::<Option<_>>()?;
    let mut seen = order.clone();
    seen.sort_unstable();
    seen.dedup();
    (seen.len() == order.len()).then_some(order)
}

/// What listing outputs through libwayshot needs, without which it panics or skips outputs.
pub(crate) fn check_output_globals(conn: &Connection) -> Result<()> {
    let (globals, _queue) = registry_queue_init::<Probe>(conn).context("reading the Wayland registry")?;
    let list: Vec<(String, u32)> = globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect();
    outputs_supported(&list)
}

/// xdg-output 3 and every `wl_output` at version 4 or later.
fn outputs_supported(globals: &[(String, u32)]) -> Result<()> {
    let version = |name: &str| globals.iter().filter(|(i, _)| i == name).map(|(_, v)| *v).max();
    ensure!(super::xdg_output::version_supported(version("zxdg_output_manager_v1")), "no xdg-output v3");
    let outputs: Vec<u32> = globals.iter().filter(|(i, _)| i == "wl_output").map(|(_, v)| *v).collect();
    ensure!(!outputs.is_empty() && outputs.iter().all(|&v| v >= 4), "no wl_output, or one older than version 4");
    Ok(())
}

/// libwayshot panics without `zxdg_output_manager_v1` version 3 and skips `wl_output`s older than version 4, so the
/// registry is checked first.
fn check_globals(conn: &Connection) -> Result<()> {
    let (globals, _queue) = registry_queue_init::<Probe>(conn).context("reading the Wayland registry")?;
    let list: Vec<(String, u32)> = globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect();
    globals_supported(&list)
}

/// Screencopy 3, xdg-output 3, `wl_shm`, and every `wl_output` at version 4 or later.
fn globals_supported(globals: &[(String, u32)]) -> Result<()> {
    let version = |name: &str| globals.iter().filter(|(i, _)| i == name).map(|(_, v)| *v).max();
    ensure!(version("zwlr_screencopy_manager_v1").is_some_and(|v| v >= 3), "no wlr-screencopy v3");
    ensure!(version("wl_shm").is_some(), "no wl_shm");
    outputs_supported(globals)
}

struct Probe;

impl Dispatch<WlRegistry, GlobalListContents> for Probe {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A 3x2 image whose pixels are numbered row by row.
    fn numbered() -> RgbaImage {
        RgbaImage::from_fn(3, 2, |x, y| Rgba([(y * 3 + x) as u8, 0, 0, 255]))
    }

    fn values(image: &RgbaImage) -> Vec<u8> {
        image.pixels().map(|p| p.0[0]).collect()
    }

    #[test]
    fn transforms_turn_frames_upright() {
        assert_eq!(rotation(Transform::Normal), Some(Rotation::None));
        assert_eq!(rotation(Transform::_90), Some(Rotation::Clockwise90));
        assert_eq!(rotation(Transform::_270), Some(Rotation::Clockwise270));
        assert_eq!(rotation(Transform::Flipped90), None);
        assert_eq!(rotation(Transform::Flipped270), None);
        // 0 1 2 / 3 4 5 turned clockwise is 3 0 / 4 1 / 5 2.
        let r = rotate(numbered(), Rotation::Clockwise90);
        assert_eq!(r.dimensions(), (2, 3));
        assert_eq!(values(&r), vec![3, 0, 4, 1, 5, 2]);
        assert_eq!(values(&rotate(numbered(), Rotation::Clockwise270)), vec![2, 5, 1, 4, 0, 3]);
        assert_eq!(values(&rotate(numbered(), Rotation::Clockwise180)), vec![5, 4, 3, 2, 1, 0]);
        assert_eq!(values(&rotate(numbered(), Rotation::FlipHorizontal)), vec![2, 1, 0, 5, 4, 3]);
        assert_eq!(values(&rotate(numbered(), Rotation::FlipVertical)), vec![3, 4, 5, 0, 1, 2]);
    }

    /// The size xcap gives a monitor of `physical` pixels at `scale`: it truncates `physical / scale` and
    /// `monitor_geometry` multiplies back.
    fn xcap_size(physical: (u32, u32), scale: f32) -> (u32, u32) {
        let logical = ((physical.0 as f32 / scale) as u32, (physical.1 as f32 / scale) as u32);
        let (bounds, _) = crate::monitor_geometry("linux", (0, 0, logical.0, logical.1), scale, scale);
        (bounds.width, bounds.height)
    }

    #[test]
    fn frames_fit_xcap_monitors_at_every_scale() {
        for (physical, scale) in [((1920, 1080), 1.0), ((3840, 2160), 1.25), ((2560, 1440), 1.5), ((2560, 1600), 1.5), ((3840, 2160), 2.0), ((2880, 1800), 1.75)] {
            assert!(size_matches(physical, xcap_size(physical, scale)), "{physical:?} at {scale}: {:?}", xcap_size(physical, scale));
        }
        // A portrait monitor: the landscape frame is turned to 1080x1920 before it is compared.
        let frame = rotate(RgbaImage::new(1920, 1080), Rotation::Clockwise90);
        assert!(size_matches(frame.dimensions(), xcap_size((1080, 1920), 1.0)));
        assert!(size_matches(rotate(RgbaImage::new(2560, 1440), Rotation::Clockwise270).dimensions(), xcap_size((1440, 2560), 1.5)));
        assert!(!size_matches((1920, 1080), (1080, 1920)));
        assert!(!size_matches((3840, 2160), (3072, 1728)));
        assert!(!size_matches((0, 0), (0, 0)));
    }

    #[test]
    fn outputs_match_monitors_by_name() {
        assert_eq!(match_outputs(&["XWAYLAND0"], &["eDP-1"]), Some(vec![0]));
        assert_eq!(match_outputs(&["DP-1", "eDP-1"], &["eDP-1", "DP-1"]), Some(vec![1, 0]));
        assert_eq!(match_outputs(&["DP-1", "DP-2"], &["DP-1", "HDMI-A-1"]), None);
        assert_eq!(match_outputs(&["DP-1", "DP-1"], &["DP-1", "DP-2"]), None);
        assert_eq!(match_outputs(&[], &["DP-1"]), None);
    }

    /// A sway on the headless backend in a private runtime directory, killed and removed when the guard drops, also
    /// after a failed assertion.
    struct Sway {
        child: std::process::Child,
        dir: std::path::PathBuf,
        ipc: std::path::PathBuf,
        socket: std::path::PathBuf,
        /// The connection that owns the virtual pointer, which goes away with it.
        pointer: Option<std::os::unix::net::UnixStream>,
    }

    impl Sway {
        /// `None` when there is no `sway` to run, or it did not come up (the test is skipped).
        fn start() -> Option<Self> {
            use std::process::{Command, Stdio};
            let dir = sharex_test_support::temp_path("sway");
            std::fs::create_dir_all(&dir).ok()?;
            let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let config = dir.join("config");
            std::fs::write(&config, "output HEADLESS-1 resolution 400x300 position 0 0\nseat seat0 xcursor_theme Adwaita 24\n").ok()?;
            let child = Command::new("sway")
                .arg("-c")
                .arg(&config)
                .env("XDG_RUNTIME_DIR", &dir)
                .env("WLR_BACKENDS", "headless")
                .env("WLR_LIBINPUT_NO_DEVICES", "1")
                .env("WLR_RENDERER", "pixman")
                .env("XCURSOR_THEME", "Adwaita")
                .env("XCURSOR_SIZE", "24")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("SWAYSOCK")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let child = match child {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipped: no sway ({e})");
                    let _ = std::fs::remove_dir_all(&dir);
                    return None;
                }
            };
            let mut sway = Self { child, dir, ipc: Default::default(), socket: Default::default(), pointer: None };
            for _ in 0..100 {
                let names: Vec<_> = std::fs::read_dir(&sway.dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                let ipc = names.iter().find(|n| n.starts_with("sway-ipc.") && n.ends_with(".sock"));
                let socket = names.iter().find(|n| n.starts_with("wayland-") && !n.ends_with(".lock"));
                if let (Some(ipc), Some(socket)) = (ipc, socket) {
                    sway.ipc = sway.dir.join(ipc);
                    sway.socket = sway.dir.join(socket);
                    return Some(sway);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            eprintln!("skipped: sway did not come up");
            None
        }

        /// Gives the seat a pointer, which a headless sway has none of, so it has a cursor to draw: a
        /// `zwlr_virtual_pointer_v1` made over the plain wire protocol (no protocol crate is needed for these few
        /// requests). Returns whether the compositor accepted it.
        fn add_virtual_pointer(&mut self) -> bool {
            match virtual_pointer(&self.socket) {
                Some(stream) => {
                    self.pointer = Some(stream);
                    true
                }
                None => false,
            }
        }

        fn connection(&self) -> Connection {
            Connection::from_socket(std::os::unix::net::UnixStream::connect(&self.socket).expect("the sway socket")).expect("a Wayland connection")
        }

        fn swaymsg(&self, args: &[&str]) -> bool {
            std::process::Command::new("swaymsg").arg("-s").arg(&self.ipc).args(args).env("XDG_RUNTIME_DIR", &self.dir).output().is_ok_and(|o| o.status.success())
        }
    }

    impl Drop for Sway {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A Wayland request on the wire: the object, the opcode and the body (already padded to 4 bytes).
    fn wire(object: u32, opcode: u16, body: &[u8]) -> Vec<u8> {
        let mut message = Vec::with_capacity(8 + body.len());
        message.extend_from_slice(&object.to_ne_bytes());
        message.extend_from_slice(&(((8 + body.len()) as u32) << 16 | u32::from(opcode)).to_ne_bytes());
        message.extend_from_slice(body);
        message
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_ne_bytes()).collect()
    }

    /// A string argument: its length with the NUL, then the bytes, padded to 4.
    fn wire_string(text: &str) -> Vec<u8> {
        let mut out = words(&[text.len() as u32 + 1]);
        out.extend_from_slice(text.as_bytes());
        out.resize(4 + (text.len() + 1).div_ceil(4) * 4, 0);
        out
    }

    /// Binds `zwlr_virtual_pointer_manager_v1` and makes a virtual pointer, left on the returned connection. `None`
    /// when the compositor has no such global or the connection fails.
    fn virtual_pointer(socket: &std::path::Path) -> Option<std::os::unix::net::UnixStream> {
        use std::io::{Read, Write};
        let mut stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).ok()?;
        // wl_display (1): get_registry -> 2, sync -> 3.
        stream.write_all(&wire(1, 1, &words(&[2]))).ok()?;
        stream.write_all(&wire(1, 0, &words(&[3]))).ok()?;
        let mut manager = None;
        'events: loop {
            let mut header = [0u8; 8];
            stream.read_exact(&mut header).ok()?;
            let object = u32::from_ne_bytes(header[..4].try_into().ok()?);
            let word = u32::from_ne_bytes(header[4..].try_into().ok()?);
            let (size, opcode) = ((word >> 16) as usize, (word & 0xffff) as u16);
            let mut body = vec![0u8; size.checked_sub(8)?];
            stream.read_exact(&mut body).ok()?;
            match (object, opcode) {
                // wl_registry.global(name, interface, version)
                (2, 0) => {
                    let name = u32::from_ne_bytes(body.get(..4)?.try_into().ok()?);
                    let len = u32::from_ne_bytes(body.get(4..8)?.try_into().ok()?) as usize;
                    let interface = std::str::from_utf8(body.get(8..8 + len.checked_sub(1)?)?).ok()?;
                    let version = u32::from_ne_bytes(body.get(8 + len.div_ceil(4) * 4..)?.get(..4)?.try_into().ok()?);
                    if interface == "zwlr_virtual_pointer_manager_v1" {
                        manager = Some((name, version));
                    }
                }
                // wl_callback.done
                (3, 0) => break 'events,
                _ => {}
            }
        }
        let (name, version) = manager?;
        // wl_registry.bind(name, interface, version, id 4); manager.create_virtual_pointer(seat null, id 5).
        let mut bind = words(&[name]);
        bind.extend(wire_string("zwlr_virtual_pointer_manager_v1"));
        bind.extend(words(&[version.min(1), 4]));
        stream.write_all(&wire(2, 0, &bind)).ok()?;
        stream.write_all(&wire(4, 0, &words(&[0, 5]))).ok()?;
        // zwlr_virtual_pointer_v1.motion_absolute(time, x, y, x_extent, y_extent), then frame.
        stream.write_all(&wire(5, 1, &words(&[0, 20, 20, 400, 300]))).ok()?;
        stream.write_all(&wire(5, 4, &[])).ok()?;
        // A round trip, so the compositor has made the pointer before the caller goes on.
        stream.write_all(&wire(1, 0, &words(&[6]))).ok()?;
        loop {
            let mut header = [0u8; 8];
            stream.read_exact(&mut header).ok()?;
            let object = u32::from_ne_bytes(header[..4].try_into().ok()?);
            let word = u32::from_ne_bytes(header[4..].try_into().ok()?);
            let mut body = vec![0u8; ((word >> 16) as usize).checked_sub(8)?];
            stream.read_exact(&mut body).ok()?;
            // wl_display.error (object 1, opcode 0) means the compositor refused something.
            if object == 1 && word & 0xffff == 0 {
                return None;
            }
            if object == 6 {
                return Some(stream);
            }
        }
    }

    /// #1594: `overlay_cursor` makes the compositor draw its cursor into the frame, around where the seat's cursor
    /// is, and only there.
    #[test]
    fn sway_draws_the_cursor_into_the_frame_on_request() {
        if !std::path::Path::new("/usr/share/icons/Adwaita/cursors").exists() {
            eprintln!("skipped: no Adwaita cursor theme for sway to draw");
            return;
        }
        let Some(mut sway) = Sway::start() else { return };
        if !sway.add_virtual_pointer() {
            eprintln!("skipped: sway has no virtual pointer to give its seat a cursor");
            return;
        }
        // Sway draws the seat's cursor once it has moved after the pointer came, so it is moved twice.
        if !sway.swaymsg(&["seat", "seat0", "cursor", "set", "190", "140"]) || !sway.swaymsg(&["seat", "seat0", "cursor", "set", "200", "150"]) {
            eprintln!("skipped: sway would not move the seat's cursor");
            return;
        }
        let monitor = MonitorInfo {
            name: "HEADLESS-1".into(),
            primary: true,
            bounds: crate::PixelRect { x: 0, y: 0, width: 400, height: 300 },
            scale_factor: 1.0,
            logical: (0.0, 0.0, 400.0, 300.0),
            id: 0,
        };
        let grab = |include_cursor| capture_from_connection(sway.connection(), std::slice::from_ref(&monitor), include_cursor).expect("a screencopy frame").images.remove(0);
        let without = grab(false);
        // The compositor draws its cursor from the next frame on, so the grab is repeated for a moment.
        let mut with = grab(true);
        for _ in 0..40 {
            if with != without {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            with = grab(true);
        }
        assert_eq!(without.dimensions(), with.dimensions());
        let changed: Vec<(u32, u32)> = with.enumerate_pixels().filter(|(x, y, p)| without.get_pixel(*x, *y) != *p).map(|(x, y, _)| (x, y)).collect();
        assert!(!changed.is_empty(), "the cursor is not in the frame");
        // The cursor image is at most 128 pixels square, with its hotspot near its top left corner.
        assert!(changed.iter().all(|&(x, y)| (200 - 8..200 + 128).contains(&x) && (150 - 8..150 + 128).contains(&y)), "changed pixels away from the cursor: {changed:?}");
    }

    #[test]
    fn registry_check_needs_every_protocol() {
        let all = || -> Vec<(String, u32)> {
            [("zwlr_screencopy_manager_v1", 3), ("zxdg_output_manager_v1", 3), ("wl_shm", 1), ("wl_output", 4)].iter().map(|(n, v)| (n.to_string(), *v)).collect()
        };
        assert!(globals_supported(&all()).is_ok());
        let mut old_output = all();
        old_output.push(("wl_output".into(), 3));
        assert!(globals_supported(&old_output).is_err());
        for missing in ["zwlr_screencopy_manager_v1", "zxdg_output_manager_v1", "wl_shm", "wl_output"] {
            let list: Vec<_> = all().into_iter().filter(|(n, _)| n != missing).collect();
            assert!(globals_supported(&list).is_err(), "{missing}");
        }
        let old_screencopy: Vec<_> = all().into_iter().map(|(n, v)| if n == "zwlr_screencopy_manager_v1" { (n, 2) } else { (n, v) }).collect();
        assert!(globals_supported(&old_screencopy).is_err());
    }
}
