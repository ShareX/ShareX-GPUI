//! The Display diagnostics report (`ShareX/Presentation/DisplayDiagnostics/DisplayDiagnosticsCollector.cs`): what the
//! system and ShareX know about the monitors, as one plain text report and the monitors to draw.
//!
//! [`crate::sys::display`] reads the system into a [`Snapshot`]; everything here is pure, so the report is tested
//! without a window. The report stays in English on purpose, like ShareX's: it is written for the people who read bug
//! reports, whatever language ShareX is shown in.
//!
//! Where ShareX reports what Avalonia sees, this reports what GPUI sees: GPUI gives displays in logical pixels and
//! has no per-display scale, so its lines say so and only the display count is compared with Windows.

use std::fmt::Write as _;

/// `LabelWidth`: labels are padded to 30 characters, after their colon.
const LABEL_WIDTH: usize = 30;

/// A rectangle in desktop pixels (`System.Drawing.Rectangle`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Rect { x, y, width, height }
    }

    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect { x: left, y: top, width: right - left, height: bottom - top }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// `Rectangle.Union`.
    pub fn union(&self, other: &Rect) -> Rect {
        Rect::from_ltrb(self.x.min(other.x), self.y.min(other.y), self.right().max(other.right()), self.bottom().max(other.bottom()))
    }

    /// `Rectangle.Intersect`: empty (all zero) when they do not overlap.
    pub fn intersect(&self, other: &Rect) -> Rect {
        let (l, t) = (self.x.max(other.x), self.y.max(other.y));
        let (r, b) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        if r >= l && b >= t { Rect::from_ltrb(l, t, r, b) } else { Rect::default() }
    }

    /// `Rectangle.IntersectsWith`.
    pub fn intersects(&self, other: &Rect) -> bool {
        other.x < self.right() && self.x < other.right() && other.y < self.bottom() && self.y < other.bottom()
    }

    /// `Rectangle.Contains(Point)`.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    fn inflate(&self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x - dx, y: self.y - dy, width: self.width + 2 * dx, height: self.height + 2 * dy }
    }

    fn area(&self) -> i64 {
        self.width as i64 * self.height as i64
    }
}

/// `Combine`: the union of the rectangles, or an empty rectangle when there are none.
pub fn combine(rects: impl IntoIterator<Item = Rect>) -> Rect {
    rects.into_iter().reduce(|a, b| a.union(&b)).unwrap_or_default()
}

/// A rectangle in GPUI's logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LogicalRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What GPUI reports for a display.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuiDisplay {
    /// GPUI's id of the display.
    pub id: u64,
    pub bounds: LogicalRect,
    pub working_area: LogicalRect,
}

/// Everything the report is made of, read once per Refresh.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// `yyyy-MM-dd HH:mm:ss zzz`.
    pub generated: String,
    pub app: AppInfo,
    pub system: System,
}

/// `AppendApplication`.
#[derive(Clone, Debug, Default)]
pub struct AppInfo {
    pub version: String,
    pub build: String,
    pub elevated: bool,
    /// The GPUI Kit version, where ShareX gives the Avalonia version.
    pub gpui_kit: String,
    pub process_architecture: String,
    pub language: String,
}

#[derive(Clone, Debug)]
pub enum System {
    Windows(Box<WindowsSnapshot>),
    Other(OtherSnapshot),
}

impl Default for System {
    fn default() -> Self {
        System::Other(OtherSnapshot::default())
    }
}

/// `CollectAvaloniaOnly`: what the UI knows on other systems.
#[derive(Clone, Debug, Default)]
pub struct OtherSnapshot {
    pub os_description: String,
    pub session: Option<String>,
    pub desktop: Option<String>,
    pub monitors: Vec<OtherMonitor>,
}

#[derive(Clone, Debug, Default)]
pub struct OtherMonitor {
    pub name: String,
    pub primary: bool,
    pub bounds: Rect,
    pub working_area: Rect,
    pub scale_percent: i32,
}

#[derive(Clone, Debug, Default)]
pub struct WindowsSnapshot {
    pub version: WindowsVersion,
    /// `GetProcessDpiAwareness` as ShareX words it: "Per-monitor v2 (process: per-monitor aware)".
    pub dpi_awareness: String,
    pub system_dpi: Option<u32>,
    pub compatibility_user: Option<String>,
    pub compatibility_machine: Option<String>,
    pub gdi_virtual_screen: Rect,
    pub gdi_monitor_count: i32,
    pub same_display_format: bool,
    /// The desktop ShareX captures (`CaptureHelpers.GetScreenBounds`): the union of the monitors it captures.
    pub capture_bounds: Rect,
    pub gpui_displays: Vec<GpuiDisplay>,
    pub monitors: Vec<WindowsMonitor>,
    pub taskbar: Option<Taskbar>,
    pub secondary_taskbars: Vec<Rect>,
    pub adapters: Vec<DisplayDevice>,
    pub cursor: Option<(i32, i32)>,
    pub physical_cursor: Option<(i32, i32)>,
    /// The number of the monitor `MonitorFromPoint` gives for the cursor.
    pub cursor_monitor: Option<i32>,
    pub window: WindowInfo,
    pub capture: Option<CaptureSettings>,
}

#[derive(Clone, Debug, Default)]
pub struct WindowsVersion {
    pub edition: String,
    pub version: String,
    pub build: String,
    pub os_architecture: String,
}

#[derive(Clone, Debug, Default)]
pub struct WindowsMonitor {
    /// `\\.\DISPLAY<n>`'s number, or 100 and up for other names.
    pub number: i32,
    pub device_name: String,
    pub primary: bool,
    pub bounds: Rect,
    pub working_area: Rect,
    pub effective_dpi: Option<(u32, u32)>,
    pub angular_dpi: Option<(u32, u32)>,
    pub raw_dpi: Option<(u32, u32)>,
    pub windows_scale: Option<i32>,
    pub mode: Option<DisplayMode>,
    pub adapter: Option<DisplayDevice>,
    pub monitor_device: Option<DisplayDevice>,
    pub target: Option<DisplayTarget>,
    pub gpui: Option<GpuiDisplay>,
}

impl WindowsMonitor {
    /// `ScalePercent`: the effective DPI over 96, else 100.
    pub fn scale_percent(&self) -> i32 {
        self.effective_dpi.map_or(100, |(x, _)| round(x as f64 * 100.0 / 96.0) as i32)
    }

    /// `Name`: the monitor's friendly name, else its device string.
    pub fn name(&self) -> String {
        let friendly = self.target.as_ref().map(|t| t.friendly_name.as_str()).filter(|s| !s.trim().is_empty());
        let device = self.monitor_device.as_ref().map(|d| d.device_string.as_str()).filter(|s| !s.trim().is_empty());
        friendly.or(device).unwrap_or("Unknown monitor").to_string()
    }
}

/// `DisplayDiagnosticsNative.DisplayMode`: `EnumDisplaySettingsEx(ENUM_CURRENT_SETTINGS)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub x: i32,
    pub y: i32,
    pub bits_per_pixel: i32,
    pub frequency: i32,
    pub orientation: i32,
}

/// `DISPLAY_DEVICE`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayDevice {
    pub device_name: String,
    pub device_string: String,
    pub device_key: String,
    /// The adapter's driver version and date from its registry key, for the Graphics adapters section.
    pub driver: String,
}

/// `DisplayTargetInfo`: one active display path from `QueryDisplayConfig`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayTarget {
    pub source_device_name: String,
    pub friendly_name: String,
    pub output_technology: String,
    pub refresh_rate: f64,
    pub advanced_color_supported: bool,
    pub advanced_color_enabled: bool,
    pub bits_per_color_channel: u32,
    pub sdr_white_level_nits: u32,
}

/// The main taskbar from `SHAppBarMessage`: its edge (0 left, 1 top, 2 right, 3 bottom), bounds and auto-hide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taskbar {
    pub edge: u32,
    pub bounds: Rect,
    pub auto_hide: bool,
}

/// `AppendThisWindow`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowInfo {
    pub bounds: Option<Rect>,
    pub dpi: Option<u32>,
    pub scale_factor: f32,
}

/// `AppendCaptureSettings`: the default task's capture settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureSettings {
    pub show_cursor: bool,
    pub capture_transparent: bool,
    pub hdr_color_correction: bool,
    pub active_monitor_mode: bool,
    pub detect_windows: bool,
    pub detect_controls: bool,
    pub show_magnifier: bool,
    pub screen_record_use_native: bool,
    pub ffmpeg_video_source: String,
    pub toast_monitor: String,
    pub toast_monitor_device_name: String,
}

/// A monitor for the layout view (`DisplayDiagnosticsMonitor`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutMonitor {
    pub number: i32,
    pub name: String,
    pub primary: bool,
    pub bounds: Rect,
    pub working_area: Rect,
    pub scale_percent: i32,
}

/// `DisplayDiagnosticsResult`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub monitors: Vec<LayoutMonitor>,
    pub findings: Vec<String>,
    pub cursor: Option<(i32, i32)>,
    pub text: String,
}

/// `Collect`: the report of a snapshot.
pub fn build(snapshot: &Snapshot) -> Report {
    match &snapshot.system {
        System::Windows(windows) => build_windows(snapshot, windows),
        System::Other(other) => build_other(snapshot, other),
    }
}

/// The report text when collecting failed, as ShareX shows it.
pub fn failed(error: &str) -> Report {
    Report { text: format!("Display diagnostics failed:{NL}{error}"), ..Default::default() }
}

/// `Environment.NewLine`.
#[cfg(windows)]
pub const NL: &str = "\r\n";
#[cfg(not(windows))]
pub const NL: &str = "\n";

struct Writer(String);

impl Writer {
    fn section(&mut self, title: &str) {
        self.0.push_str(title);
        self.0.push_str(NL);
    }

    fn line(&mut self, label: &str, value: &str) {
        let _ = write!(self.0, "  {:<LABEL_WIDTH$}{value}{NL}", format!("{label}:"));
    }

    fn text(&mut self, text: &str) {
        self.0.push_str(text);
        self.0.push_str(NL);
    }

    fn blank(&mut self) {
        self.0.push_str(NL);
    }

    fn finish(self) -> String {
        format!("{}{NL}", self.0.trim_end())
    }
}

fn header(w: &mut Writer, snapshot: &Snapshot) {
    w.text("ShareX display diagnostics");
    w.text(&"=".repeat(26));
    w.line("Generated", &snapshot.generated);
    w.blank();
}

fn application(w: &mut Writer, app: &AppInfo) {
    w.section("ShareX");
    w.line("Version", &app.version);
    w.line("Build", &app.build);
    w.line("Elevated", yes_no(app.elevated));
    w.line("GPUI Kit", &app.gpui_kit);
    w.line("Process architecture", &app.process_architecture);
    w.line("Language", &app.language);
    w.blank();
}

fn build_other(snapshot: &Snapshot, s: &OtherSnapshot) -> Report {
    let mut w = Writer(String::new());
    header(&mut w, snapshot);
    application(&mut w, &snapshot.app);

    w.section("Operating system");
    w.line("Description", &s.os_description);
    w.line("Session", s.session.as_deref().unwrap_or("Unknown"));
    w.line("Desktop", s.desktop.as_deref().unwrap_or("Unknown"));
    w.blank();

    let mut monitors = Vec::new();
    for (i, m) in s.monitors.iter().enumerate() {
        let number = i as i32 + 1;
        w.section(&format!("Monitor {number}{}", if m.primary { " (primary)" } else { "" }));
        w.line("Name", if m.name.is_empty() { "Unknown" } else { &m.name });
        w.line("Bounds", &format_rect(&m.bounds));
        w.line("Working area", &format_rect(&m.working_area));
        w.line("Scale", &format!("{}%", m.scale_percent));
        w.blank();
        monitors.push(LayoutMonitor {
            number,
            name: m.name.clone(),
            primary: m.primary,
            bounds: m.bounds,
            working_area: m.working_area,
            scale_percent: m.scale_percent,
        });
    }

    Report { monitors, findings: Vec::new(), cursor: None, text: w.finish() }
}

fn build_windows(snapshot: &Snapshot, s: &WindowsSnapshot) -> Report {
    let mut findings = Vec::new();
    let mut w = Writer(String::new());
    let mut monitors: Vec<&WindowsMonitor> = s.monitors.iter().collect();
    monitors.sort_by_key(|m| m.number);

    header(&mut w, snapshot);
    let findings_at = w.0.len();

    application(&mut w, &snapshot.app);
    windows_version(&mut w, &s.version);
    dpi(&mut w, &mut findings, s);
    virtual_screen(&mut w, &mut findings, s, &monitors);
    monitor_sections(&mut w, &mut findings, &monitors);
    arrangement(&mut w, &mut findings, &monitors);
    taskbars(&mut w, &mut findings, s, &monitors);
    graphics(&mut w, &s.adapters);
    cursor(&mut w, &mut findings, s);
    this_window(&mut w, &s.window, &monitors);
    capture_settings(&mut w, s.capture.as_ref());

    let mut text = String::new();
    text.push_str("Findings");
    text.push_str(NL);
    if findings.is_empty() {
        text.push_str("  - Nothing unusual detected.");
        text.push_str(NL);
    }
    for finding in &findings {
        let _ = write!(text, "  - {finding}{NL}");
    }
    text.push_str(NL);
    w.0.insert_str(findings_at, &text);

    Report {
        monitors: monitors
            .iter()
            .map(|m| LayoutMonitor {
                number: m.number,
                name: m.name(),
                primary: m.primary,
                bounds: m.bounds,
                working_area: m.working_area,
                scale_percent: m.scale_percent(),
            })
            .collect(),
        findings,
        cursor: s.cursor,
        text: w.finish(),
    }
}

fn windows_version(w: &mut Writer, v: &WindowsVersion) {
    w.section("Windows");
    w.line("Edition", &v.edition);
    w.line("Version", &v.version);
    w.line("Build", &v.build);
    w.line("OS architecture", &v.os_architecture);
    w.blank();
}

/// `AppendWindows`: Windows 11 still reports "Windows 10" as its product name.
pub fn windows_edition(product_name: &str, build: &str) -> String {
    match build.parse::<u32>() {
        Ok(n) if n >= 22000 => product_name.replace("Windows 10", "Windows 11"),
        _ => product_name.to_string(),
    }
}

fn dpi(w: &mut Writer, findings: &mut Vec<String>, s: &WindowsSnapshot) {
    w.section("DPI awareness");
    w.line("Thread DPI awareness", &s.dpi_awareness);
    if !s.dpi_awareness.starts_with("Per-monitor v2") {
        findings.push(format!(
            "ShareX is not running per-monitor v2 DPI aware ({}). Capture coordinates can be scaled by Windows.",
            s.dpi_awareness
        ));
    }
    w.line("System DPI", &s.system_dpi.map_or("Unknown".into(), |d| format!("{d} ({})", percent(d))));
    let shown = |v: &Option<String>| v.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("None").to_string();
    w.line("Compatibility (user)", &shown(&s.compatibility_user));
    w.line("Compatibility (all users)", &shown(&s.compatibility_machine));
    let layers = format!("{} {}", s.compatibility_user.as_deref().unwrap_or(""), s.compatibility_machine.as_deref().unwrap_or(""));
    if layers.to_ascii_lowercase().contains("dpi") {
        findings.push(
            "A Windows compatibility setting overrides high DPI scaling for ShareX.exe (Properties > Compatibility > \
             Change high DPI settings). Turn it off and test again."
                .into(),
        );
    }
    w.blank();
}

fn virtual_screen(w: &mut Writer, findings: &mut Vec<String>, s: &WindowsSnapshot, monitors: &[&WindowsMonitor]) {
    w.section("Virtual screen");
    let gdi = s.gdi_virtual_screen;
    let native = combine(monitors.iter().map(|m| m.bounds));
    w.line("GDI virtual screen", &format_rect(&gdi));
    w.line("Monitor bounds combined", &format_rect(&native));
    w.line("ShareX capture bounds", &format_rect(&s.capture_bounds));
    w.line(
        "Monitor count",
        &format!("GDI {}, enumerated {}, GPUI {}", s.gdi_monitor_count, monitors.len(), s.gpui_displays.len()),
    );
    w.line("Same display format", yes_no(s.same_display_format));

    if gdi != native || s.capture_bounds != native {
        findings.push(format!(
            "The desktop bounds disagree: GDI {}, monitors {}, ShareX {}.",
            format_rect(&gdi),
            format_rect(&native),
            format_rect(&s.capture_bounds)
        ));
    }
    if s.gpui_displays.len() != monitors.len() {
        findings.push(format!("GPUI sees {} displays but Windows lists {} monitors.", s.gpui_displays.len(), monitors.len()));
    }
    if native.x < 0 || native.y < 0 {
        findings.push(format!("The desktop extends left of or above the primary monitor (origin {}, {}).", native.x, native.y));
    }
    w.blank();
}

fn monitor_sections(w: &mut Writer, findings: &mut Vec<String>, monitors: &[&WindowsMonitor]) {
    for m in monitors {
        w.section(&format!("Monitor {}{}", m.number, if m.primary { " (primary)" } else { "" }));
        w.line("Name", &m.name());
        w.line("Device", &m.device_name);
        if let Some(target) = &m.target {
            w.line("Connection", &target.output_technology);
        }
        w.line("Graphics adapter", m.adapter.as_ref().map_or("Unknown", |a| a.device_string.as_str()));
        w.line("Bounds", &format_rect(&m.bounds));
        w.line("Working area", &format!("{}  insets {}", format_rect(&m.working_area), format_insets(&m.bounds, &m.working_area)));

        if let Some(mode) = &m.mode {
            w.line(
                "Display mode",
                &format!(
                    "{} x {} at {}, {}, {} Hz, {}-bit, {}",
                    mode.width,
                    mode.height,
                    mode.x,
                    mode.y,
                    mode.frequency,
                    mode.bits_per_pixel,
                    orientation_name(mode.orientation)
                ),
            );
            if mode.width != m.bounds.width || mode.height != m.bounds.height {
                findings.push(format!(
                    "Monitor {} reports {} x {} to ShareX but runs at {} x {}, so ShareX is being given scaled (virtualised) coordinates.",
                    m.number, m.bounds.width, m.bounds.height, mode.width, mode.height
                ));
            }
            if mode.orientation != 0 {
                findings.push(format!("Monitor {} is rotated ({}).", m.number, orientation_name(mode.orientation)));
            }
        }

        let scale = m.scale_percent();
        w.line("Scale", &format!("{scale}%"));
        w.line("Effective DPI", &format_dpi(m.effective_dpi));
        w.line("Angular DPI", &format_dpi(m.angular_dpi));
        w.line("Raw DPI", &format_dpi(m.raw_dpi));
        w.line("Windows scale factor", &m.windows_scale.map_or("Unknown".into(), |s| format!("{s}%")));
        let logical = |v: i32| round(v as f64 * 100.0 / scale.max(1) as f64);
        w.line("Size in logical pixels", &format!("{} x {}", logical(m.bounds.width), logical(m.bounds.height)));

        match &m.gpui {
            Some(d) => w.line(
                "GPUI",
                &format!("bounds {}, working area {} (logical pixels)", format_logical(&d.bounds), format_logical(&d.working_area)),
            ),
            None => w.line("GPUI", "Not matched to a display"),
        }

        if let Some(t) = &m.target {
            if t.refresh_rate > 0.0 {
                w.line("Refresh rate", &format!("{} Hz", format_number(t.refresh_rate, 2)));
            }
            let mut hdr = if !t.advanced_color_supported {
                "Not supported".to_string()
            } else if t.advanced_color_enabled {
                "On".to_string()
            } else {
                "Off".to_string()
            };
            if t.advanced_color_enabled && t.sdr_white_level_nits > 0 {
                let _ = write!(hdr, ", SDR content brightness {} nits", t.sdr_white_level_nits);
            }
            if t.bits_per_color_channel > 0 {
                let _ = write!(hdr, ", {} bits per channel", t.bits_per_color_channel);
            }
            w.line("HDR", &hdr);
        }
        w.blank();
    }

    let mut scales: Vec<i32> = monitors.iter().map(|m| m.scale_percent()).collect();
    scales.sort_unstable();
    scales.dedup();
    if scales.len() > 1 {
        let list: Vec<String> = scales.iter().map(|s| format!("{s}%")).collect();
        findings.insert(
            0,
            format!("Monitors use different scaling ({}). Most region capture offset reports come from mixed scaling.", list.join(", ")),
        );
    }
}

fn arrangement(w: &mut Writer, findings: &mut Vec<String>, monitors: &[&WindowsMonitor]) {
    w.section("Arrangement");
    if monitors.len() < 2 {
        w.text("  Single monitor.");
        w.blank();
        return;
    }

    for monitor in monitors {
        let a = monitor.bounds;
        let mut touches_any = false;
        for other in monitors.iter().filter(|o| o.number > monitor.number) {
            let b = other.bounds;
            let mut relation = None;
            let (mut start, mut end) = (0, 0);
            if a.right() == b.x || b.right() == a.x {
                if a.bottom().min(b.bottom()) > a.y.max(b.y) {
                    relation = Some(if a.right() == b.x { "left of" } else { "right of" });
                    start = b.y - a.y;
                    end = b.bottom() - a.bottom();
                }
            } else if (a.bottom() == b.y || b.bottom() == a.y) && a.right().min(b.right()) > a.x.max(b.x) {
                relation = Some(if a.bottom() == b.y { "above" } else { "below" });
                start = b.x - a.x;
                end = b.right() - a.right();
            }

            let Some(relation) = relation else {
                if a.intersects(&b) {
                    w.text(&format!("  Monitor {} overlaps monitor {}.", monitor.number, other.number));
                    findings.push(format!("Monitors {} and {} overlap ({}).", monitor.number, other.number, format_rect(&a.intersect(&b))));
                    touches_any = true;
                }
                continue;
            };

            touches_any = true;
            let vertical = matches!(relation, "left of" | "right of");
            let edges = if start == 0 && end == 0 {
                "edges aligned".to_string()
            } else if vertical {
                format!("top edges differ by {start} px, bottom edges by {end} px")
            } else {
                format!("left edges differ by {start} px, right edges by {end} px")
            };
            w.text(&format!("  Monitor {} is {relation} monitor {}: {edges}.", monitor.number, other.number));
            if (start != 0 || end != 0) && monitor.scale_percent() != other.scale_percent() {
                findings.push(format!(
                    "Monitors {} ({}%) and {} ({}%) have different scaling and are not aligned, so one overhangs the other. \
                     This arrangement is linked to region capture offsets.",
                    monitor.number,
                    monitor.scale_percent(),
                    other.number,
                    other.scale_percent()
                ));
            }
        }

        if !touches_any && monitors.iter().filter(|o| o.number != monitor.number).all(|o| !touches(&a, &o.bounds)) {
            w.text(&format!("  Monitor {} does not touch any other monitor.", monitor.number));
            findings.push(format!("Monitor {} does not touch any other monitor, leaving a gap in the desktop.", monitor.number));
        }
    }
    w.blank();
}

fn touches(a: &Rect, b: &Rect) -> bool {
    a.inflate(1, 1).intersects(b)
}

fn taskbars(w: &mut Writer, findings: &mut Vec<String>, s: &WindowsSnapshot, monitors: &[&WindowsMonitor]) {
    w.section("Taskbars and app bars");
    let mut bars = Vec::new();
    match &s.taskbar {
        Some(t) => {
            bars.push(t.bounds);
            w.line(
                "Main taskbar",
                &format!(
                    "{}, {}{}, on monitor {}",
                    edge_name(t.edge),
                    format_rect(&t.bounds),
                    if t.auto_hide { ", auto-hide" } else { "" },
                    find_monitor_number(monitors, &t.bounds)
                ),
            );
            if t.edge != 3 {
                findings.push(format!(
                    "The taskbar is on the {} edge. Side and top taskbars have caused overlay offsets.",
                    edge_name(t.edge).to_lowercase()
                ));
            }
        }
        None => w.line("Main taskbar", "Not found"),
    }
    for secondary in &s.secondary_taskbars {
        bars.push(*secondary);
        w.line("Secondary taskbar", &format!("{}, on monitor {}", format_rect(secondary), find_monitor_number(monitors, secondary)));
    }

    // Work-area insets that no taskbar explains belong to app bars or docked toolbars.
    for m in monitors {
        let (area, work) = (m.bounds, m.working_area);
        let insets = [
            ("left", work.x - area.x),
            ("top", work.y - area.y),
            ("right", area.right() - work.right()),
            ("bottom", area.bottom() - work.bottom()),
        ];
        for (edge, size) in insets.into_iter().filter(|(_, size)| *size > 0) {
            let strip = match edge {
                "left" => Rect::new(area.x, area.y, size, area.height),
                "top" => Rect::new(area.x, area.y, area.width, size),
                "right" => Rect::new(area.right() - size, area.y, size, area.height),
                _ => Rect::new(area.x, area.bottom() - size, area.width, size),
            };
            if !bars.iter().any(|b| b.intersects(&strip)) {
                w.line("Other app bar", &format!("monitor {}, {edge} edge, {size} px", m.number));
                findings.push(format!(
                    "Something other than the taskbar reserves {size} px at the {edge} of monitor {} \
                     (an app bar such as yasb or a docked toolbar). App bars have shifted capture overlays.",
                    m.number
                ));
            }
        }
    }
    w.blank();
}

fn graphics(w: &mut Writer, adapters: &[DisplayDevice]) {
    w.section("Graphics adapters");
    let mut seen = std::collections::HashSet::new();
    for a in adapters {
        if !seen.insert(format!("{}|{}", a.device_string, a.device_key).to_lowercase()) {
            continue;
        }
        let value = if a.driver.is_empty() { a.device_string.clone() } else { format!("{}, driver {}", a.device_string, a.driver) };
        w.line(&a.device_name, &value);
    }
    w.blank();
}

/// `GetDriverVersion`: the version, with the date in brackets when there is one.
pub fn driver_text(version: &str, date: &str) -> String {
    if date.is_empty() { version.to_string() } else { format!("{version} ({date})") }
}

fn cursor(w: &mut Writer, findings: &mut Vec<String>, s: &WindowsSnapshot) {
    w.section("Cursor");
    let point = |p: Option<(i32, i32)>| p.map_or("Unknown".to_string(), |(x, y)| format!("{x}, {y}"));
    w.line("Position", &point(s.cursor));
    w.line("Physical position", &point(s.physical_cursor));
    if let Some((x, y)) = s.cursor {
        w.line("On monitor", &s.cursor_monitor.map_or("None".to_string(), |n| n.to_string()));
        if let Some((px, py)) = s.physical_cursor
            && (px, py) != (x, y)
        {
            findings.push(format!("The cursor position differs between logical ({x}, {y}) and physical ({px}, {py}) coordinates."));
        }
    }
    w.blank();
}

fn this_window(w: &mut Writer, window: &WindowInfo, monitors: &[&WindowsMonitor]) {
    w.section("This window");
    w.line("Window bounds", &window.bounds.map_or("Unknown".to_string(), |b| format_rect(&b)));
    w.line("Window DPI", &window.dpi.map_or("Unknown".to_string(), |d| format!("{d} ({})", percent(d))));
    w.line("GPUI scale factor", &format_number(window.scale_factor as f64, 3));
    if let Some(bounds) = &window.bounds {
        w.line("On monitor", &find_monitor_number(monitors, bounds));
    }
    w.blank();
}

fn capture_settings(w: &mut Writer, capture: Option<&CaptureSettings>) {
    w.section("Capture settings");
    let Some(c) = capture else {
        w.text("  Not loaded.");
        return;
    };
    w.line("Show cursor", yes_no(c.show_cursor));
    w.line("Capture transparent", yes_no(c.capture_transparent));
    w.line("HDR colour correction", yes_no(c.hdr_color_correction));
    w.line("Restrict to active monitor", yes_no(c.active_monitor_mode));
    w.line("Detect windows", yes_no(c.detect_windows));
    w.line("Detect controls", yes_no(c.detect_controls));
    w.line("Show magnifier", yes_no(c.show_magnifier));
    let recorder = if c.screen_record_use_native { "Native".to_string() } else { format!("FFmpeg ({})", c.ffmpeg_video_source) };
    w.line("Screen recorder", &recorder);
    let device = if c.toast_monitor_device_name.is_empty() { String::new() } else { format!(" ({})", c.toast_monitor_device_name) };
    w.line("Toast monitor", &format!("{}{device}", c.toast_monitor));
}

/// `FindMonitorNumber`: the monitor that holds most of the rectangle, or "none".
fn find_monitor_number(monitors: &[&WindowsMonitor], bounds: &Rect) -> String {
    let mut best: Option<(&WindowsMonitor, i64)> = None;
    for m in monitors {
        let area = m.bounds.intersect(bounds).area();
        // `OrderByDescending` is stable: the first of equal areas wins.
        if area > 0 && best.is_none_or(|(_, a)| area > a) {
            best = Some((m, area));
        }
    }
    best.map_or("none".to_string(), |(m, _)| m.number.to_string())
}

/// `GetDisplayNumber`: the number of a `\\.\DISPLAY<n>` device.
pub fn display_number(device_name: &str) -> Option<i32> {
    const PREFIX: &str = r"\\.\DISPLAY";
    let head = device_name.get(..PREFIX.len())?;
    let digits = &device_name[PREFIX.len()..];
    if !head.eq_ignore_ascii_case(PREFIX) || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// `Format(Rectangle)`.
pub fn format_rect(r: &Rect) -> String {
    format!("X={} Y={} W={} H={}", r.x, r.y, r.width, r.height)
}

fn format_logical(r: &LogicalRect) -> String {
    format!("X={} Y={} W={} H={}", format_number(r.x as f64, 2), format_number(r.y as f64, 2), format_number(r.width as f64, 2), format_number(r.height as f64, 2))
}

/// `FormatInsets`.
pub fn format_insets(bounds: &Rect, work: &Rect) -> String {
    format!("L={} T={} R={} B={}", work.x - bounds.x, work.y - bounds.y, bounds.right() - work.right(), bounds.bottom() - work.bottom())
}

/// `FormatDpi`: one number when both axes agree.
pub fn format_dpi(dpi: Option<(u32, u32)>) -> String {
    match dpi {
        Some((x, y)) if x == y => x.to_string(),
        Some((x, y)) => format!("{x} x {y}"),
        None => "Unknown".into(),
    }
}

/// `Percent(dpi)`: the scale a DPI stands for.
pub fn percent(dpi: u32) -> String {
    format!("{}%", round(dpi as f64 * 100.0 / 96.0))
}

/// `ToString("0.##")` (up to `decimals` places, no trailing zeros) with the invariant culture.
pub fn format_number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.into() }
}

/// `Math.Round`: halves go to the even neighbour.
fn round(value: f64) -> i64 {
    value.round_ties_even() as i64
}

fn yes_no(value: bool) -> &'static str {
    if value { "Yes" } else { "No" }
}

/// `GetOrientationName`.
pub fn orientation_name(orientation: i32) -> &'static str {
    match orientation {
        1 => "portrait (90°)",
        2 => "landscape flipped (180°)",
        3 => "portrait flipped (270°)",
        _ => "landscape",
    }
}

/// `GetEdgeName`.
pub fn edge_name(edge: u32) -> &'static str {
    match edge {
        0 => "Left",
        1 => "Top",
        2 => "Right",
        _ => "Bottom",
    }
}

/// `DisplayConfigHelper.GetOutputTechnologyName`.
pub fn output_technology_name(value: u32) -> String {
    match value {
        0xFFFF_FFFF => "Other",
        0 => "VGA",
        1 => "S-Video",
        2 => "Composite video",
        3 => "Component video",
        4 => "DVI",
        5 => "HDMI",
        6 => "LVDS",
        8 => "D-Jpn",
        9 => "SDI",
        10 => "DisplayPort",
        11 => "Embedded DisplayPort",
        12 => "UDI",
        13 => "Embedded UDI",
        14 => "SDTV dongle",
        15 => "Miracast",
        16 => "Indirect (wired)",
        17 => "Indirect (virtual)",
        18 => "DisplayPort (USB tunnel)",
        0x8000_0000 => "Internal",
        _ => return format!("Unknown ({value})"),
    }
    .to_string()
}

/// `RuntimeInformation.ProcessArchitecture.ToString()` for a Rust target architecture.
pub fn architecture_name(arch: &str) -> String {
    match arch {
        "x86_64" => "X64",
        "x86" => "X86",
        "aarch64" => "Arm64",
        "arm" => "Arm",
        "wasm32" => "Wasm",
        "s390x" => "S390x",
        "loongarch64" => "LoongArch64",
        "powerpc64" => "Ppc64le",
        "riscv64" => "RiscV64",
        other => other,
    }
    .to_string()
}

/// `Interop.OSReleaseFile.GetPrettyName`: the first non-empty `PRETTY_NAME` of an os-release file, else `NAME VERSION`
/// (or `NAME` alone), without one pair of matching quotes; nothing without a `NAME`.
pub fn pretty_name(os_release: &str) -> Option<String> {
    fn field<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
        let value = line.strip_prefix(prefix)?;
        let b = value.as_bytes();
        let quoted = b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[0] == b[b.len() - 1];
        Some(if quoted { &value[1..value.len() - 1] } else { value })
    }
    let (mut name, mut version) = ("", "");
    for line in os_release.lines() {
        if let Some(pretty) = field(line, "PRETTY_NAME=") {
            if !pretty.is_empty() {
                return Some(pretty.to_string());
            }
        } else if let Some(v) = field(line, "NAME=") {
            name = v;
        } else if let Some(v) = field(line, "VERSION=") {
            version = v;
        }
    }
    match (name.is_empty(), version.is_empty()) {
        (true, _) => None,
        (false, true) => Some(name.to_string()),
        (false, false) => Some(format!("{name} {version}")),
    }
}

/// `ApplicationInfo.VersionText` from the main window title (`ShareX Rust 0.3.1 Dev Portable`).
pub fn version_text(title: &str) -> String {
    title.strip_prefix("ShareX Rust ").unwrap_or(title).to_string()
}

/// `SuggestedFileName`: `ShareX-display-diagnostics-yyyy-MM-dd-HHmmss.txt`.
pub fn suggested_file_name(now: &chrono::DateTime<chrono::Local>) -> String {
    format!("ShareX-display-diagnostics-{}.txt", now.format("%Y-%m-%d-%H%M%S"))
}

/// ShareX's copy of GPUI Kit (`[patch.crates-io]` in the root `Cargo.toml`). The version before `+` is the one the
/// workspace pins (`gpui-kit = "=…"`).
pub const GPUI_KIT_VERSION: &str = "1.1.0+sharex.1";

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(number: i32, primary: bool, bounds: Rect, work: Rect, dpi: u32) -> WindowsMonitor {
        WindowsMonitor {
            number,
            device_name: format!(r"\\.\DISPLAY{number}"),
            primary,
            bounds,
            working_area: work,
            effective_dpi: Some((dpi, dpi)),
            angular_dpi: Some((dpi, dpi)),
            raw_dpi: Some((92, 93)),
            windows_scale: Some((dpi * 100 / 96) as i32),
            mode: Some(DisplayMode {
                width: bounds.width,
                height: bounds.height,
                x: bounds.x,
                y: bounds.y,
                bits_per_pixel: 32,
                frequency: 60,
                orientation: 0,
            }),
            adapter: Some(DisplayDevice { device_string: "NVIDIA GeForce RTX 4070".into(), ..Default::default() }),
            monitor_device: Some(DisplayDevice { device_string: "Generic PnP Monitor".into(), ..Default::default() }),
            target: Some(DisplayTarget {
                source_device_name: format!(r"\\.\DISPLAY{number}"),
                friendly_name: format!("DELL U27{number}"),
                output_technology: "DisplayPort".into(),
                refresh_rate: 59.951,
                advanced_color_supported: true,
                advanced_color_enabled: false,
                bits_per_color_channel: 8,
                sdr_white_level_nits: 0,
            }),
            gpui: None,
        }
    }

    fn snapshot(monitors: Vec<WindowsMonitor>) -> Snapshot {
        let desktop = combine(monitors.iter().map(|m| m.bounds));
        let gpui = monitors.iter().map(|_| GpuiDisplay::default()).collect();
        Snapshot {
            generated: "2026-11-24 10:00:00 +00:00".into(),
            app: AppInfo {
                version: "22.4 Dev".into(),
                build: "Debug".into(),
                elevated: false,
                gpui_kit: GPUI_KIT_VERSION.into(),
                process_architecture: "X64".into(),
                language: "en".into(),
            },
            system: System::Windows(Box::new(WindowsSnapshot {
                version: WindowsVersion {
                    edition: "Windows 11 Pro".into(),
                    version: "24H2".into(),
                    build: "26100.1".into(),
                    os_architecture: "X64".into(),
                },
                dpi_awareness: "Per-monitor v2 (process: per-monitor aware)".into(),
                system_dpi: Some(96),
                gdi_virtual_screen: desktop,
                gdi_monitor_count: monitors.len() as i32,
                same_display_format: true,
                capture_bounds: desktop,
                gpui_displays: gpui,
                taskbar: Some(Taskbar { edge: 3, bounds: Rect::new(0, 1032, 1920, 48), auto_hide: false }),
                cursor: Some((100, 200)),
                physical_cursor: Some((100, 200)),
                cursor_monitor: Some(1),
                window: WindowInfo { bounds: Some(Rect::new(500, 100, 900, 740)), dpi: Some(96), scale_factor: 1.0 },
                capture: Some(CaptureSettings {
                    show_cursor: true,
                    screen_record_use_native: true,
                    toast_monitor: "ActiveMonitor".into(),
                    ..Default::default()
                }),
                monitors,
                ..Default::default()
            })),
        }
    }

    fn single() -> Snapshot {
        snapshot(vec![monitor(1, true, Rect::new(0, 0, 1920, 1080), Rect::new(0, 0, 1920, 1032), 96)])
    }

    #[test]
    fn lines_pad_their_labels_to_thirty_characters() {
        let mut w = Writer(String::new());
        w.line("Bounds", "X=0");
        assert_eq!(w.0, format!("  Bounds:                       X=0{NL}"));
    }

    #[test]
    fn a_single_monitor_report_matches_sharex() {
        let report = build(&single());
        let expected = [
            "ShareX display diagnostics",
            "==========================",
            "  Generated:                    2026-11-24 10:00:00 +00:00",
            "",
            "Findings",
            "  - Nothing unusual detected.",
            "",
            "ShareX",
            "  Version:                      22.4 Dev",
            "  Build:                        Debug",
            "  Elevated:                     No",
            "  GPUI Kit:                     1.1.0+sharex.1",
            "  Process architecture:         X64",
            "  Language:                     en",
            "",
            "Windows",
            "  Edition:                      Windows 11 Pro",
            "  Version:                      24H2",
            "  Build:                        26100.1",
            "  OS architecture:              X64",
            "",
            "DPI awareness",
            "  Thread DPI awareness:         Per-monitor v2 (process: per-monitor aware)",
            "  System DPI:                   96 (100%)",
            "  Compatibility (user):         None",
            "  Compatibility (all users):    None",
            "",
            "Virtual screen",
            "  GDI virtual screen:           X=0 Y=0 W=1920 H=1080",
            "  Monitor bounds combined:      X=0 Y=0 W=1920 H=1080",
            "  ShareX capture bounds:        X=0 Y=0 W=1920 H=1080",
            "  Monitor count:                GDI 1, enumerated 1, GPUI 1",
            "  Same display format:          Yes",
            "",
            "Monitor 1 (primary)",
            "  Name:                         DELL U271",
            r"  Device:                       \\.\DISPLAY1",
            "  Connection:                   DisplayPort",
            "  Graphics adapter:             NVIDIA GeForce RTX 4070",
            "  Bounds:                       X=0 Y=0 W=1920 H=1080",
            "  Working area:                 X=0 Y=0 W=1920 H=1032  insets L=0 T=0 R=0 B=48",
            "  Display mode:                 1920 x 1080 at 0, 0, 60 Hz, 32-bit, landscape",
            "  Scale:                        100%",
            "  Effective DPI:                96",
            "  Angular DPI:                  96",
            "  Raw DPI:                      92 x 93",
            "  Windows scale factor:         100%",
            "  Size in logical pixels:       1920 x 1080",
            "  GPUI:                         Not matched to a display",
            "  Refresh rate:                 59.95 Hz",
            "  HDR:                          Off, 8 bits per channel",
            "",
            "Arrangement",
            "  Single monitor.",
            "",
            "Taskbars and app bars",
            "  Main taskbar:                 Bottom, X=0 Y=1032 W=1920 H=48, on monitor 1",
            "",
            "Graphics adapters",
            "",
            "Cursor",
            "  Position:                     100, 200",
            "  Physical position:            100, 200",
            "  On monitor:                   1",
            "",
            "This window",
            "  Window bounds:                X=500 Y=100 W=900 H=740",
            "  Window DPI:                   96 (100%)",
            "  GPUI scale factor:            1",
            "  On monitor:                   1",
            "",
            "Capture settings",
            "  Show cursor:                  Yes",
            "  Capture transparent:          No",
            "  HDR colour correction:        No",
            "  Restrict to active monitor:   No",
            "  Detect windows:               No",
            "  Detect controls:              No",
            "  Show magnifier:               No",
            "  Screen recorder:              Native",
            "  Toast monitor:                ActiveMonitor",
        ]
        .join(NL)
            + NL;
        assert_eq!(report.text, expected);
        assert!(report.findings.is_empty());
        assert_eq!(report.cursor, Some((100, 200)));
        assert_eq!(
            report.monitors,
            vec![LayoutMonitor {
                number: 1,
                name: "DELL U271".into(),
                primary: true,
                bounds: Rect::new(0, 0, 1920, 1080),
                working_area: Rect::new(0, 0, 1920, 1032),
                scale_percent: 100,
            }]
        );
    }

    #[test]
    fn mixed_scaling_and_an_overhang_are_findings_listed_first() {
        let mut snap = snapshot(vec![
            monitor(2, false, Rect::new(1920, -200, 2560, 1440), Rect::new(1920, -200, 2560, 1440), 144),
            monitor(1, true, Rect::new(0, 0, 1920, 1080), Rect::new(0, 0, 1920, 1032), 96),
        ]);
        if let System::Windows(w) = &mut snap.system {
            w.gpui_displays.pop();
        }
        let report = build(&snap);
        assert_eq!(
            report.findings,
            vec![
                "Monitors use different scaling (100%, 150%). Most region capture offset reports come from mixed scaling.".to_string(),
                "GPUI sees 1 displays but Windows lists 2 monitors.".to_string(),
                "The desktop extends left of or above the primary monitor (origin 0, -200).".to_string(),
                "Monitors 1 (100%) and 2 (150%) have different scaling and are not aligned, so one overhangs the other. \
                 This arrangement is linked to region capture offsets."
                    .to_string(),
            ]
        );
        assert!(report.text.contains(&format!("  Monitor 1 is left of monitor 2: top edges differ by -200 px, bottom edges by 160 px.{NL}")));
        // Monitors are listed by number, whatever order Windows enumerates them in.
        assert!(report.text.find("Monitor 1 (primary)").unwrap() < report.text.find(&format!("{NL}Monitor 2{NL}")).unwrap());
        assert_eq!(report.monitors.iter().map(|m| m.number).collect::<Vec<_>>(), vec![1, 2]);
        let gpui = GpuiDisplay { id: 0,
            bounds: LogicalRect { x: 1280.0, y: -133.33, width: 1706.67, height: 960.0 },
            working_area: LogicalRect { x: 1280.0, y: -133.33, width: 1706.67, height: 928.5 },
        };
        if let System::Windows(w) = &mut snap.system {
            w.monitors[0].gpui = Some(gpui);
        }
        assert!(build(&snap).text.contains(
            "  GPUI:                         bounds X=1280 Y=-133.33 W=1706.67 H=960, working area X=1280 Y=-133.33 W=1706.67 H=928.5 (logical pixels)"
        ));
        assert!(report.text.contains("  Size in logical pixels:       1707 x 960"));
    }

    #[test]
    fn gaps_overlaps_rotation_and_app_bars_are_reported() {
        let mut rotated = monitor(3, false, Rect::new(5000, 0, 1080, 1920), Rect::new(5000, 0, 1080, 1920), 96);
        rotated.mode = Some(DisplayMode { width: 1920, height: 1080, bits_per_pixel: 32, frequency: 60, orientation: 1, ..Default::default() });
        let snap = snapshot(vec![
            monitor(1, true, Rect::new(0, 0, 1920, 1080), Rect::new(0, 40, 1920, 992), 96),
            monitor(2, false, Rect::new(1900, 0, 1920, 1080), Rect::new(1900, 0, 1920, 1080), 96),
            rotated,
        ]);
        let report = build(&snap);
        let text = &report.text;
        assert!(text.contains("  Monitor 1 overlaps monitor 2."));
        assert!(text.contains("  Monitor 3 does not touch any other monitor."));
        assert!(text.contains("  Other app bar:                monitor 1, top edge, 40 px"));
        assert!(text.contains("  Display mode:                 1920 x 1080 at 0, 0, 60 Hz, 32-bit, portrait (90°)"));
        assert!(report.findings.contains(&"Monitors 1 and 2 overlap (X=1900 Y=0 W=20 H=1080).".to_string()));
        assert!(report.findings.contains(&"Monitor 3 is rotated (portrait (90°)).".to_string()));
        assert!(report.findings.contains(
            &"Monitor 3 reports 1080 x 1920 to ShareX but runs at 1920 x 1080, so ShareX is being given scaled (virtualised) coordinates."
                .to_string()
        ));
        assert!(report.findings.iter().any(|f| f.starts_with("Something other than the taskbar reserves 40 px at the top of monitor 1")));
    }

    #[test]
    fn monitors_stacked_vertically_and_aligned() {
        let snap = snapshot(vec![
            monitor(1, true, Rect::new(0, 0, 1920, 1080), Rect::new(0, 0, 1920, 1032), 96),
            monitor(2, false, Rect::new(0, 1080, 1920, 1080), Rect::new(0, 1080, 1920, 1080), 96),
        ]);
        let report = build(&snap);
        assert!(report.text.contains("  Monitor 1 is above monitor 2: edges aligned."));
        assert!(report.findings.is_empty(), "{:?}", report.findings);
    }

    #[test]
    fn windows_specific_findings() {
        let mut snap = single();
        if let System::Windows(w) = &mut snap.system {
            w.dpi_awareness = "System aware (process: system aware)".into();
            w.compatibility_user = Some("~ HIGHDPIAWARE".into());
            w.physical_cursor = Some((150, 300));
            w.taskbar = Some(Taskbar { edge: 0, bounds: Rect::new(0, 0, 48, 1080), auto_hide: true });
            w.gdi_virtual_screen = Rect::new(0, 0, 1280, 720);
            w.capture = None;
            w.monitors[0].target.as_mut().unwrap().advanced_color_enabled = true;
            w.monitors[0].target.as_mut().unwrap().sdr_white_level_nits = 240;
        }
        let report = build(&snap);
        assert_eq!(
            report.findings,
            vec![
                "ShareX is not running per-monitor v2 DPI aware (System aware (process: system aware)). Capture coordinates can be scaled by Windows.",
                "A Windows compatibility setting overrides high DPI scaling for ShareX.exe (Properties > Compatibility > Change high DPI settings). Turn it off and test again.",
                "The desktop bounds disagree: GDI X=0 Y=0 W=1280 H=720, monitors X=0 Y=0 W=1920 H=1080, ShareX X=0 Y=0 W=1920 H=1080.",
                "The taskbar is on the left edge. Side and top taskbars have caused overlay offsets.",
                "The cursor position differs between logical (100, 200) and physical (150, 300) coordinates.",
            ]
        );
        assert!(report.text.contains("  Main taskbar:                 Left, X=0 Y=0 W=48 H=1080, auto-hide, on monitor 1"));
        assert!(report.text.contains("  HDR:                          On, SDR content brightness 240 nits, 8 bits per channel"));
        assert!(report.text.ends_with(&format!("Capture settings{NL}  Not loaded.{NL}")));
    }

    #[test]
    fn other_systems_list_what_the_ui_knows() {
        let snap = Snapshot {
            generated: "2026-11-24 10:00:00 +01:00".into(),
            app: AppInfo { version: "22.4 Dev".into(), build: "Release".into(), gpui_kit: "0.10.0".into(), process_architecture: "Arm64".into(), language: "de".into(), elevated: false },
            system: System::Other(OtherSnapshot {
                os_description: "Linux 6.8.0 #1 SMP".into(),
                session: Some("wayland".into()),
                desktop: None,
                monitors: vec![OtherMonitor { name: String::new(), primary: true, bounds: Rect::new(0, 0, 2560, 1440), working_area: Rect::new(0, 32, 2560, 1408), scale_percent: 125 }],
            }),
        };
        let report = build(&snap);
        assert!(report.text.contains(&format!(
            "Operating system{NL}  Description:                  Linux 6.8.0 #1 SMP{NL}  Session:                      wayland{NL}  Desktop:                      Unknown{NL}{NL}Monitor 1 (primary){NL}  Name:                         Unknown{NL}  Bounds:                       X=0 Y=0 W=2560 H=1440{NL}  Working area:                 X=0 Y=32 W=2560 H=1408{NL}  Scale:                        125%{NL}"
        )));
        assert!(!report.text.contains("Findings"));
        assert!(report.text.ends_with(&format!("125%{NL}")));
        assert_eq!(report.monitors[0].scale_percent, 125);
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(display_number(r"\\.\DISPLAY12"), Some(12));
        assert_eq!(display_number(r"\\.\display3"), Some(3));
        assert_eq!(display_number(r"\\.\DISPLAY"), None);
        assert_eq!(display_number(r"\\.\DISPLAY1a"), None);
        assert_eq!(display_number("eDP-1"), None);
        assert_eq!(format_dpi(Some((96, 96))), "96");
        assert_eq!(format_dpi(Some((96, 120))), "96 x 120");
        assert_eq!(format_dpi(None), "Unknown");
        assert_eq!(percent(120), "125%");
        assert_eq!(percent(144), "150%");
        // Math.Round rounds halves to even: 132 / 96 = 137.5%.
        assert_eq!(percent(132), "138%");
        assert_eq!(percent(84), "88%");
        assert_eq!(format_number(59.951, 2), "59.95");
        assert_eq!(format_number(60.0, 2), "60");
        assert_eq!(format_number(1.25, 3), "1.25");
        assert_eq!(format_number(1.5, 3), "1.5");
        assert_eq!(format_insets(&Rect::new(0, 0, 100, 100), &Rect::new(10, 5, 80, 85)), "L=10 T=5 R=10 B=10");
        assert_eq!(windows_edition("Windows 10 Pro", "26100"), "Windows 11 Pro");
        assert_eq!(windows_edition("Windows 10 Pro", "19045"), "Windows 10 Pro");
        assert_eq!(output_technology_name(10), "DisplayPort");
        assert_eq!(output_technology_name(0x8000_0000), "Internal");
        assert_eq!(output_technology_name(7), "Unknown (7)");
        assert_eq!(architecture_name("x86_64"), "X64");
        assert_eq!(architecture_name("aarch64"), "Arm64");
        assert_eq!(version_text("ShareX Rust 22.4 Dev Portable"), "22.4 Dev Portable");
        assert_eq!(driver_text("32.0.15.6094", "8-14-2024"), "32.0.15.6094 (8-14-2024)");
        assert_eq!(driver_text("1.0", ""), "1.0");
        assert_eq!(edge_name(1), "Top");
        assert_eq!(pretty_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(), Some("Ubuntu 24.04.1 LTS"));
        assert_eq!(pretty_name("PRETTY_NAME=Arch Linux").as_deref(), Some("Arch Linux"));
        assert_eq!(pretty_name("PRETTY_NAME='Fedora Linux 41'").as_deref(), Some("Fedora Linux 41"));
        assert_eq!(pretty_name("ID=x\nPRETTY_NAME=\"\""), None);
        assert_eq!(pretty_name("ID=x"), None);
        assert_eq!(pretty_name("NAME=\"Gentoo\"\nVERSION=\"2.17\"\nVERSION_ID=2.17\nPRETTY_NAME=\"\"").as_deref(), Some("Gentoo 2.17"));
        assert_eq!(pretty_name("NAME=Void").as_deref(), Some("Void"));
        assert_eq!(pretty_name("VERSION=1").as_deref(), None);
        let now = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 11, 24, 9, 5, 7).unwrap();
        assert_eq!(suggested_file_name(&now), "ShareX-display-diagnostics-2026-11-24-090507.txt");
        assert_eq!(failed("boom").text, format!("Display diagnostics failed:{NL}boom"));
    }

    #[test]
    fn graphics_adapters_are_listed_once() {
        let mut snap = single();
        if let System::Windows(w) = &mut snap.system {
            let gpu = DisplayDevice { device_name: r"\\.\DISPLAY1".into(), device_string: "GPU".into(), device_key: "key".into(), driver: "1.0 (1-1-2026)".into() };
            w.adapters = vec![gpu.clone(), DisplayDevice { device_name: r"\\.\DISPLAY2".into(), ..gpu.clone() }, DisplayDevice { device_name: r"\\.\DISPLAY3".into(), device_string: "Other".into(), ..Default::default() }];
        }
        let text = build(&snap).text;
        assert!(text.contains(&format!("Graphics adapters{NL}  \\\\.\\DISPLAY1:                 GPU, driver 1.0 (1-1-2026){NL}  \\\\.\\DISPLAY3:                 Other{NL}{NL}")));
    }

    #[test]
    fn the_gpui_kit_version_is_the_one_the_workspace_pins() {
        let manifest = include_str!("../../../Cargo.toml");
        let upstream = GPUI_KIT_VERSION.split('+').next().unwrap();
        assert!(manifest.contains(&format!("gpui-kit\", version = \"={upstream}\"")), "update GPUI_KIT_VERSION");
    }

    #[test]
    fn rect_operations_follow_system_drawing() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(a.intersect(&Rect::new(20, 20, 5, 5)), Rect::default());
        assert!(!a.intersects(&Rect::new(10, 0, 5, 5)));
        assert!(touches(&a, &Rect::new(10, 0, 5, 5)));
        assert!(!touches(&a, &Rect::new(12, 0, 5, 5)));
        assert_eq!(combine([]), Rect::default());
        assert_eq!(combine([a, Rect::new(-5, 5, 5, 20)]), Rect::new(-5, 0, 15, 25));
        assert!(a.contains(0, 0) && !a.contains(10, 0));
    }
}
