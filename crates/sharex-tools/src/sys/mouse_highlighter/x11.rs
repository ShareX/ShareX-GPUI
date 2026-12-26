//! Mouse highlighter on X11, the counterpart of the Windows hook and layered windows, which ShareX has on Windows
//! only.
//!
//! - Input (`MouseHighlighterMouseHook`): XInput 2 raw events (`RawMotion`, `RawButtonPress`, `RawButtonRelease`)
//!   selected on the root window for the master devices, read on their own thread with their own connection. Raw
//!   events reach every client that asks, whichever window is under the pointer and even while another client grabs
//!   it (XI 2.1), and asking grabs nothing, so the clicks still go where they would. They carry no position, so the
//!   thread asks the server for the pointer (`QueryPointer`) once per batch of motion and at each button. The X Record
//!   extension would carry positions too, but needs a second connection kept in a blocking request and is turned off
//!   on some servers; XInput 2 is in every X server since 2009.
//! - Overlay (`MouseHighlighterOverlayWindow`): an override-redirect window per monitor on the 32-bit ARGB visual,
//!   with an empty input shape (Shape 1.1), so every click passes through it. As on Windows, each frame moves and
//!   sizes it to the effects and raises it above the other windows, and it is unmapped while there are none. Without
//!   a compositing manager (no `_NET_WM_CM_Sn` owner) an ARGB window is drawn opaque, so the window's bounding shape
//!   is cut to the effects' well covered pixels, drawn in their own color.

use super::input_buffer::InputBuffer;
use super::x11_frame::{self, ByteOrder};
use super::RawButtonEvent;
use crate::mouse_highlighter::Rect;
use anyhow::Context as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
    ImageFormat, ImageOrder, Mapping, PropMode, Rectangle, StackMode, VisualClass, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// `XIAllMasterDevices`: the master pointer's raw events, whichever device moved it (a mouse, a touchpad, XTEST).
const ALL_MASTER_DEVICES: u16 = 1;

/// Refuses on a Wayland session ([`x11_frame::is_wayland_session`]); why is shown after `MouseHighlighter_StartFailed`.
fn check_session() -> anyhow::Result<()> {
    if x11_frame::is_wayland_session(std::env::var_os("WAYLAND_DISPLAY").as_deref()) {
        anyhow::bail!(sharex_l10n::tr(sharex_l10n::tools::MouseHighlighter_Wayland));
    }
    Ok(())
}

fn connect() -> anyhow::Result<(RustConnection, usize)> {
    check_session()?;
    RustConnection::connect(None).context("could not connect to the X server")
}

/// `MouseHighlighterMouseHook`: the raw events on their own thread, stopped when dropped.
pub struct MouseInput {
    connection: Arc<RustConnection>,
    wake: Window,
    stop: Arc<AtomicBool>,
    buffer: Arc<InputBuffer>,
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MouseInput {
    pub fn start() -> anyhow::Result<MouseInput> {
        let (connection, screen) = connect()?;
        let root = connection.setup().roots[screen].root;
        let version = connection
            .xinput_xi_query_version(2, 2)
            .map_err(anyhow::Error::from)
            .and_then(|c| Ok(c.reply()?))
            .context("the X server has no XInput 2")?;
        anyhow::ensure!(version.major_version >= 2, "the X server has XInput {}.{}, not 2", version.major_version, version.minor_version);
        let mask = XIEventMask::RAW_MOTION | XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_BUTTON_RELEASE;
        connection
            .xinput_xi_select_events(root, &[xinput::EventMask { deviceid: ALL_MASTER_DEVICES, mask: vec![mask] }])?
            .check()
            .context("could not listen to the mouse")?;
        let map = connection.get_pointer_mapping()?.reply()?.map;
        let buffer = Arc::new(InputBuffer::new(pointer(&connection, root)?));
        // An input-only window that nobody sees: a client message to it wakes the thread to stop.
        let wake = connection.generate_id()?;
        connection.create_window(0, wake, root, -1, -1, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?.check()?;
        let connection = Arc::new(connection);
        let stop = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        let thread = {
            let (connection, stop, buffer, failure) = (connection.clone(), stop.clone(), buffer.clone(), failure.clone());
            std::thread::Builder::new().name("ShareX mouse highlighter input".into()).spawn(move || {
                if let Err(e) = read_input(&connection, root, map, &stop, &buffer)
                    && let Ok(mut f) = failure.lock()
                {
                    *f = Some(format!("{e:#}"));
                }
            })?
        };
        Ok(MouseInput { connection, wake, stop, buffer, failure, thread: Some(thread) })
    }

    pub fn position(&self) -> (i32, i32) {
        self.buffer.position()
    }

    pub fn pressed(&self) -> [bool; 3] {
        self.buffer.pressed()
    }

    /// The button events since the last call, and whether the queue overflowed in between (`ConsumeOverflow`).
    pub fn drain(&self) -> (bool, Vec<RawButtonEvent>) {
        self.buffer.drain()
    }

    /// Why the input thread stopped, when it failed.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|f| f.clone())
    }
}

impl Drop for MouseInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let wake = ClientMessageEvent::new(32, self.wake, AtomEnum::STRING, [0u32; 5]);
        let _ = self.connection.send_event(false, self.wake, EventMask::NO_EVENT, wake);
        let _ = self.connection.flush();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The pointer in root (desktop) pixels.
fn pointer(connection: &RustConnection, root: Window) -> anyhow::Result<(i32, i32)> {
    let p = connection.query_pointer(root)?.reply()?;
    Ok((i32::from(p.root_x), i32::from(p.root_y)))
}

/// The input thread: every batch of events at once, the pointer asked for only when it moved, until told to stop.
fn read_input(connection: &RustConnection, root: Window, mut map: Vec<u8>, stop: &AtomicBool, buffer: &InputBuffer) -> anyhow::Result<()> {
    loop {
        let mut event = Some(connection.wait_for_event()?);
        let mut moved = false;
        while let Some(e) = event {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            match e {
                Event::XinputRawMotion(_) => moved = true,
                Event::XinputRawButtonPress(e) | Event::XinputRawButtonRelease(e) => {
                    // Raw events carry the physical button; the pointer's mapping says which it is.
                    if let Some(button) = x11_frame::logical_button(e.detail, &map) {
                        let position = pointer(connection, root)?;
                        moved = false;
                        let pressed = e.event_type == xinput::RAW_BUTTON_PRESS_EVENT;
                        buffer.publish(RawButtonEvent { button, pressed, position, at: Instant::now() });
                    }
                }
                Event::MappingNotify(e) if e.request == Mapping::POINTER => map = connection.get_pointer_mapping()?.reply()?.map,
                _ => {}
            }
            event = connection.poll_for_event()?;
        }
        if moved {
            buffer.set_position(pointer(connection, root)?);
        }
    }
}

/// The overlays' connection, shared by the monitors' windows while any is open.
struct Display {
    connection: RustConnection,
    root: Window,
    visual: u32,
    colormap: u32,
    order: ByteOrder,
    /// `_NET_WM_CM_Sn`: owned by the compositing manager while one runs.
    compositor: u32,
    max_request: usize,
}

static DISPLAY: Mutex<Weak<Display>> = Mutex::new(Weak::new());

impl Display {
    fn shared() -> anyhow::Result<Arc<Display>> {
        let mut shared = DISPLAY.lock().map_err(|_| anyhow::anyhow!("the overlay connection is poisoned"))?;
        if let Some(display) = shared.upgrade() {
            return Ok(display);
        }
        let display = Arc::new(Display::open()?);
        *shared = Arc::downgrade(&display);
        Ok(display)
    }

    fn open() -> anyhow::Result<Display> {
        let (connection, screen_number) = connect()?;
        let screen = &connection.setup().roots[screen_number];
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == VisualClass::TRUE_COLOR && v.red_mask == 0xFF_0000 && v.green_mask == 0xFF00 && v.blue_mask == 0xFF)
            .map(|v| v.visual_id)
            .context("the X server has no 32-bit ARGB visual for a transparent window")?;
        let order = match connection.setup().image_byte_order {
            ImageOrder::MSB_FIRST => ByteOrder::MsbFirst,
            _ => ByteOrder::LsbFirst,
        };
        connection.shape_query_version()?.reply().context("the X server has no Shape extension for a click-through window")?;
        let colormap = connection.generate_id()?;
        connection.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?.check()?;
        let compositor = connection.intern_atom(false, format!("_NET_WM_CM_S{screen_number}").as_bytes())?.reply()?.atom;
        let max_request = connection.maximum_request_bytes();
        Ok(Display { connection, root, visual, colormap, order, compositor, max_request })
    }

    fn composited(&self) -> bool {
        self.connection.get_selection_owner(self.compositor).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.owner != x11rb::NONE)
    }

    /// Reads what came back on the overlays' connection; a refused request fails the overlay.
    fn check_errors(&self) -> anyhow::Result<()> {
        while let Some(event) = self.connection.poll_for_event()? {
            if let Event::Error(e) = event {
                anyhow::bail!("the X server refused a request of the overlay: {:?} (request {})", e.error_kind, e.major_opcode);
            }
        }
        Ok(())
    }

    fn atom(&self, name: &str) -> anyhow::Result<u32> {
        Ok(self.connection.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.connection.free_colormap(self.colormap);
        let _ = self.connection.flush();
    }
}

/// `MouseHighlighterOverlayWindow`: a transparent, click-through, override-redirect window on one monitor, moved and
/// sized to the effects each frame and unmapped while there are none, as the Windows overlay is. Never as large as
/// its monitor while idle: GNOME's window manager counts a monitor-sized override-redirect window as a fullscreen one.
pub struct Overlay {
    display: Arc<Display>,
    window: Window,
    gc: u32,
    screen: Rect,
    composited: bool,
    mapped: bool,
    frames: u32,
    pixels: Vec<u8>,
}

/// How often, in frames, the overlay looks for a compositing manager that started or stopped.
const COMPOSITOR_CHECK_FRAMES: u32 = 60;

fn i16_of(v: i32) -> i16 {
    v.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

fn u16_of(v: i32) -> u16 {
    v.clamp(1, u16::MAX.into()) as u16
}

impl Overlay {
    pub fn new(screen: Rect) -> anyhow::Result<Overlay> {
        anyhow::ensure!(screen.width > 0 && screen.height > 0, "the monitor has no size");
        let display = Display::shared()?;
        let c = &display.connection;
        let window = c.generate_id()?;
        let attributes = CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .colormap(display.colormap)
            .override_redirect(1)
            .event_mask(EventMask::NO_EVENT);
        c.create_window(32, window, display.root, i16_of(screen.x), i16_of(screen.y), 1, 1, 0, WindowClass::INPUT_OUTPUT, display.visual, &attributes)?
            .check()
            .context("could not create the overlay window")?;
        let mut overlay = Overlay { display: display.clone(), window, gc: 0, screen, composited: true, mapped: false, frames: 0, pixels: Vec::new() };
        // From here on the window is destroyed when `overlay` is dropped.
        let title = "ShareX - Mouse highlighter overlay";
        c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
        c.change_property8(PropMode::REPLACE, window, display.atom("_NET_WM_NAME")?, display.atom("UTF8_STRING")?, title.as_bytes())?;
        c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"sharex\0ShareX\0")?;
        let notification = display.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION")?;
        c.change_property32(PropMode::REPLACE, window, display.atom("_NET_WM_WINDOW_TYPE")?, AtomEnum::ATOM, &[notification])?;
        // Compositors that draw shadows around override-redirect windows read this (picom and the compton family).
        c.change_property32(PropMode::REPLACE, window, display.atom("_COMPTON_SHADOW")?, AtomEnum::CARDINAL, &[0])?;
        // Clicks go through: an empty input shape.
        c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, window, 0, 0, &[])?.check().context("could not make the overlay click-through")?;
        overlay.gc = c.generate_id()?;
        c.create_gc(overlay.gc, window, &CreateGCAux::new().graphics_exposures(0))?;
        overlay.set_composited(display.composited())?;
        c.flush()?;
        display.check_errors()?;
        Ok(overlay)
    }

    pub fn screen(&self) -> Rect {
        self.screen
    }

    /// `Refresh`: shows `pixmap` (premultiplied RGBA) at `bounds` (desktop pixels), or unmaps the window with nothing
    /// to show.
    pub fn show(&mut self, frame: Option<(Rect, &tiny_skia::Pixmap)>) -> anyhow::Result<()> {
        self.display.check_errors()?;
        self.frames = self.frames.wrapping_add(1);
        if self.frames.is_multiple_of(COMPOSITOR_CHECK_FRAMES) {
            let composited = self.display.composited();
            if composited != self.composited {
                self.set_composited(composited)?;
            }
        }
        let c = &self.display.connection;
        let frame = frame.filter(|(b, p)| b.width > 0 && b.height > 0 && p.width() > 0 && p.height() > 0);
        let Some((bounds, pixmap)) = frame else {
            if self.mapped {
                c.unmap_window(self.window)?;
                c.flush()?;
                self.mapped = false;
            }
            return Ok(());
        };
        let (w, h) = (bounds.width.min(pixmap.width() as i32), bounds.height.min(pixmap.height() as i32));
        let area = Rect::new(0, 0, w, h);
        let stride = pixmap.width() as usize * 4;
        if !self.composited {
            // Shown only where the effects cover the screen well, cut before the window grows so nothing else shows.
            let spans = x11_frame::opaque_spans(area, pixmap.data(), stride);
            c.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, self.window, 0, 0, &rectangles(&spans))?;
        }
        // Above the windows raised since, as `HWND_TOPMOST` keeps the Windows overlay.
        let place = ConfigureWindowAux::new().x(i32::from(i16_of(bounds.x))).y(i32::from(i16_of(bounds.y))).width(u32::from(u16_of(w))).height(u32::from(u16_of(h))).stack_mode(StackMode::ABOVE);
        c.configure_window(self.window, &place)?;
        if !self.mapped {
            c.map_window(self.window)?;
            self.mapped = true;
        }
        x11_frame::z_image(area, Some((area, pixmap.data(), stride)), self.display.order, !self.composited, &mut self.pixels);
        let rows = x11_frame::rows_per_request(w, self.display.max_request);
        let row_bytes = w as usize * 4;
        let mut y = 0;
        while y < h {
            let n = rows.min(h - y);
            let data = &self.pixels[y as usize * row_bytes..][..n as usize * row_bytes];
            c.put_image(ImageFormat::Z_PIXMAP, self.window, self.gc, w as u16, n as u16, 0, y as i16, 0, 32, data)?;
            y += n;
        }
        c.flush()?;
        Ok(())
    }

    /// With a compositing manager the window's alpha is blended and new area starts transparent. Without one the
    /// bounding shape (set each frame) cuts the window to the effects, and new area keeps what is on screen until it
    /// is drawn, rather than showing the black of a cleared ARGB window.
    fn set_composited(&mut self, composited: bool) -> anyhow::Result<()> {
        self.composited = composited;
        let c = &self.display.connection;
        if composited {
            c.shape_mask(SO::SET, SK::BOUNDING, self.window, 0, 0, x11rb::NONE)?;
            c.change_window_attributes(self.window, &ChangeWindowAttributesAux::new().background_pixel(0))?;
        } else {
            c.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, self.window, 0, 0, &[])?;
            c.change_window_attributes(self.window, &ChangeWindowAttributesAux::new().background_pixmap(x11rb::NONE))?;
        }
        Ok(())
    }
}

fn rectangles(spans: &[Rect]) -> Vec<Rectangle> {
    spans.iter().map(|r| Rectangle { x: r.x as i16, y: r.y as i16, width: r.width as u16, height: r.height as u16 }).collect()
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let c = &self.display.connection;
        if self.gc != 0 {
            let _ = c.free_gc(self.gc);
        }
        let _ = c.destroy_window(self.window);
        let _ = c.flush();
    }
}
