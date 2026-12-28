//! Display diagnostics on Windows (`DisplayDiagnosticsNative.cs`, `DisplayConfigHelper.GetDisplayTargets`): monitors,
//! DPI, display modes and devices, the display configuration, taskbars, the cursor and the Windows version.

use super::windows::{from_wide, registry_dword, wide};
use super::display::Inputs;
use crate::display_diagnostics::{
    self as dd, DisplayDevice, DisplayMode, DisplayTarget, GpuiDisplay, LogicalRect, Rect, System, Taskbar, WindowInfo,
    WindowsMonitor, WindowsSnapshot, WindowsVersion,
};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LUID, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsExW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONULL,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
use windows_sys::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow,
    GetProcessDpiAwareness, GetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED,
    MDT_ANGULAR_DPI, MDT_EFFECTIVE_DPI, MDT_RAW_DPI, MONITOR_DPI_TYPE,
};
use windows_sys::Win32::UI::Shell::{
    GetScaleFactorForMonitor, IsUserAnAdmin, SHAppBarMessage, ABM_GETSTATE, ABM_GETTASKBARPOS, APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetCursorPos, GetPhysicalCursorPos, GetSystemMetrics, GetWindowRect, IsWindowVisible, SM_CMONITORS,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_SAMEDISPLAYFORMAT, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// `ABS_AUTOHIDE`.
const ABS_AUTOHIDE: usize = 1;

/// `StartupOptions.IsAdmin` (`WindowsPrincipal.IsInRole(Administrator)`): an elevated administrator.
pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

pub fn collect(inputs: Inputs) -> System {
    // Other systems list these; Windows reads its own monitors.
    let _ = (&inputs.capture_monitors, inputs.gpui_primary);
    let natives = enumerate_monitors();
    let targets = display_targets();
    let mut fallback_number = 100;
    let monitors: Vec<(HMONITOR, WindowsMonitor)> = natives
        .into_iter()
        .map(|n| {
            let (adapter, monitor_device) = display_devices(&n.device_name);
            let number = dd::display_number(&n.device_name).unwrap_or_else(|| {
                fallback_number += 1;
                fallback_number - 1
            });
            let effective_dpi = dpi_for_monitor(n.handle, MDT_EFFECTIVE_DPI);
            let gpui = match_gpui_display(&n.bounds, effective_dpi, &inputs.gpui_displays);
            let monitor = WindowsMonitor {
                number,
                primary: n.primary,
                bounds: n.bounds,
                working_area: n.working_area,
                effective_dpi,
                angular_dpi: dpi_for_monitor(n.handle, MDT_ANGULAR_DPI),
                raw_dpi: dpi_for_monitor(n.handle, MDT_RAW_DPI),
                windows_scale: scale_factor_for_monitor(n.handle),
                mode: current_display_mode(&n.device_name),
                adapter,
                monitor_device,
                target: targets.iter().find(|t| t.source_device_name.eq_ignore_ascii_case(&n.device_name)).cloned(),
                gpui,
                device_name: n.device_name,
            };
            (n.handle, monitor)
        })
        .collect();

    let cursor = cursor_position();
    let cursor_monitor = cursor.and_then(|(x, y)| {
        let handle = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
        monitors.iter().find(|(h, _)| !handle.is_null() && *h == handle).map(|(_, m)| m.number)
    });
    let hwnd = inputs.window as HWND;
    let snapshot = WindowsSnapshot {
        version: windows_version(),
        dpi_awareness: dpi_awareness(),
        system_dpi: Some(unsafe { GetDpiForSystem() }).filter(|d| *d > 0),
        compatibility_user: compatibility_layers(HKEY_CURRENT_USER),
        compatibility_machine: compatibility_layers(HKEY_LOCAL_MACHINE),
        gdi_virtual_screen: unsafe {
            Rect::new(
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        },
        gdi_monitor_count: unsafe { GetSystemMetrics(SM_CMONITORS) },
        same_display_format: unsafe { GetSystemMetrics(SM_SAMEDISPLAYFORMAT) } != 0,
        capture_bounds: inputs.capture_bounds,
        gpui_displays: inputs.gpui_displays,
        taskbar: taskbar(),
        secondary_taskbars: secondary_taskbars(),
        adapters: attached_adapters(),
        cursor,
        physical_cursor: physical_cursor_position(),
        cursor_monitor,
        window: WindowInfo {
            bounds: (!hwnd.is_null()).then(|| window_bounds(hwnd)).flatten(),
            dpi: (!hwnd.is_null()).then(|| unsafe { GetDpiForWindow(hwnd) }).filter(|d| *d > 0),
            scale_factor: inputs.scale_factor,
        },
        capture: inputs.capture,
        monitors: monitors.into_iter().map(|(_, m)| m).collect(),
    };
    System::Windows(Box::new(snapshot))
}

/// The GPUI display of a monitor. GPUI places each display at its physical position divided by its own scale.
fn match_gpui_display(bounds: &Rect, effective_dpi: Option<(u32, u32)>, displays: &[GpuiDisplay]) -> Option<GpuiDisplay> {
    let scale = effective_dpi.map_or(1.0, |(x, _)| x as f32 / 96.0).max(0.1);
    let expected = LogicalRect {
        x: bounds.x as f32 / scale,
        y: bounds.y as f32 / scale,
        width: bounds.width as f32 / scale,
        height: bounds.height as f32 / scale,
    };
    let close = |a: f32, b: f32| (a - b).abs() <= 1.0;
    displays
        .iter()
        .find(|d| {
            let b = &d.bounds;
            close(b.x, expected.x) && close(b.y, expected.y) && close(b.width, expected.width) && close(b.height, expected.height)
        })
        .copied()
}

struct NativeMonitor {
    handle: HMONITOR,
    device_name: String,
    bounds: Rect,
    working_area: Rect,
    primary: bool,
}

fn rect(r: &RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

/// `EnumerateMonitors`.
fn enumerate_monitors() -> Vec<NativeMonitor> {
    unsafe extern "system" fn callback(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows_sys::core::BOOL {
        let list = unsafe { &mut *(data as *mut Vec<NativeMonitor>) };
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) } != 0 {
            list.push(NativeMonitor {
                handle: monitor,
                device_name: from_wide(&info.szDevice),
                bounds: rect(&info.monitorInfo.rcMonitor),
                working_area: rect(&info.monitorInfo.rcWork),
                // MONITORINFOF_PRIMARY.
                primary: info.monitorInfo.dwFlags & 1 != 0,
            });
        }
        1
    }
    let mut list: Vec<NativeMonitor> = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(callback), &mut list as *mut Vec<NativeMonitor> as LPARAM) };
    list
}

fn dpi_for_monitor(monitor: HMONITOR, kind: MONITOR_DPI_TYPE) -> Option<(u32, u32)> {
    let (mut x, mut y) = (0u32, 0u32);
    (unsafe { GetDpiForMonitor(monitor, kind, &mut x, &mut y) } == 0).then_some((x, y))
}

fn scale_factor_for_monitor(monitor: HMONITOR) -> Option<i32> {
    let mut scale = 0;
    (unsafe { GetScaleFactorForMonitor(monitor, &mut scale) } == 0).then_some(scale)
}

/// `GetCurrentDisplayMode`.
fn current_display_mode(device_name: &str) -> Option<DisplayMode> {
    let name = wide(device_name);
    let mut mode: DEVMODEW = unsafe { zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    if unsafe { EnumDisplaySettingsExW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode, 0) } == 0 {
        return None;
    }
    let display = unsafe { mode.Anonymous1.Anonymous2 };
    Some(DisplayMode {
        width: mode.dmPelsWidth as i32,
        height: mode.dmPelsHeight as i32,
        x: display.dmPosition.x,
        y: display.dmPosition.y,
        bits_per_pixel: mode.dmBitsPerPel as i32,
        frequency: mode.dmDisplayFrequency as i32,
        orientation: display.dmDisplayOrientation as i32,
    })
}

fn display_device(parent: Option<&[u16]>, index: u32) -> Option<(DisplayDevice, u32)> {
    let mut device: DISPLAY_DEVICEW = unsafe { zeroed() };
    device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
    let parent = parent.map_or(null(), |p| p.as_ptr());
    if unsafe { EnumDisplayDevicesW(parent, index, &mut device, 0) } == 0 {
        return None;
    }
    let out = DisplayDevice {
        device_name: from_wide(&device.DeviceName),
        device_string: from_wide(&device.DeviceString),
        device_key: from_wide(&device.DeviceKey),
        driver: String::new(),
    };
    Some((out, device.StateFlags))
}

/// `GetDisplayDevices`: the adapter that drives a monitor and the monitor device behind it.
fn display_devices(device_name: &str) -> (Option<DisplayDevice>, Option<DisplayDevice>) {
    let adapter = (0..).map_while(|i| display_device(None, i)).map(|(d, _)| d).find(|d| d.device_name.eq_ignore_ascii_case(device_name));
    let monitor = display_device(Some(&wide(device_name)), 0).map(|(d, _)| d);
    (adapter, monitor)
}

/// `GetAttachedAdapters`, with each adapter's driver version.
fn attached_adapters() -> Vec<DisplayDevice> {
    (0..)
        .map_while(|i| display_device(None, i))
        .filter(|(_, flags)| flags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != 0)
        .map(|(mut d, _)| {
            d.driver = driver_version(&d.device_key);
            d
        })
        .collect()
}

/// `GetDriverVersion`: `DriverVersion` and `DriverDate` from the adapter's registry key.
fn driver_version(device_key: &str) -> String {
    const PREFIX: &str = r"\Registry\Machine\";
    let Some(head) = device_key.get(..PREFIX.len()) else { return String::new() };
    if !head.eq_ignore_ascii_case(PREFIX) {
        return String::new();
    }
    let key = &device_key[PREFIX.len()..];
    let version = registry_string(HKEY_LOCAL_MACHINE, key, "DriverVersion").unwrap_or_default();
    let date = registry_string(HKEY_LOCAL_MACHINE, key, "DriverDate").unwrap_or_default();
    dd::driver_text(&version, &date)
}

fn registry_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) != 0 || size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        size = (buffer.len() * 2) as u32;
        if RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), buffer.as_mut_ptr().cast(), &mut size) != 0 {
            return None;
        }
        Some(from_wide(&buffer))
    }
}

/// `GetCompatibilityLayers`: the compatibility settings saved for this executable.
fn compatibility_layers(root: HKEY) -> Option<String> {
    let path = std::env::current_exe().ok()?;
    registry_string(root, r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers", &path.to_string_lossy())
}

/// The registry's key for the Windows version.
const VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// `GetOperatingSystemProductName`: the registry's product name, with Windows 11's right (the C# log calls it Windows 10).
pub fn os_product_name() -> String {
    let name = registry_string(HKEY_LOCAL_MACHINE, VERSION_KEY, "ProductName").unwrap_or_else(|| "Microsoft Windows NT".into());
    dd::windows_edition(&name, &build_number())
}

fn build_number() -> String {
    registry_string(HKEY_LOCAL_MACHINE, VERSION_KEY, "CurrentBuild").unwrap_or_default()
}

/// `AppendWindows`.
fn windows_version() -> WindowsVersion {
    let build = build_number();
    let version = registry_string(HKEY_LOCAL_MACHINE, VERSION_KEY, "DisplayVersion")
        .or_else(|| registry_string(HKEY_LOCAL_MACHINE, VERSION_KEY, "ReleaseId"))
        .unwrap_or_else(|| "Unknown".into());
    let full_build = match registry_dword(HKEY_LOCAL_MACHINE, VERSION_KEY, "UBR") {
        Some(ubr) => format!("{build}.{ubr}"),
        None => build.clone(),
    };
    WindowsVersion { edition: os_product_name(), version, build: full_build, os_architecture: os_architecture() }
}

/// `RuntimeInformation.OSArchitecture`: the machine Windows runs on, also under emulation.
fn os_architecture() -> String {
    let (mut process, mut native): (IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE) = (0, 0);
    if unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) } != 0 {
        match native {
            IMAGE_FILE_MACHINE_AMD64 => return "X64".into(),
            IMAGE_FILE_MACHINE_ARM64 => return "Arm64".into(),
            IMAGE_FILE_MACHINE_I386 => return "X86".into(),
            _ => {}
        }
    }
    dd::architecture_name(std::env::consts::ARCH)
}

/// `GetProcessDpiAwareness`: the thread's DPI awareness, and the process's.
fn dpi_awareness() -> String {
    unsafe {
        let context = GetThreadDpiAwarenessContext();
        let mut name = if AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 {
            "Per-monitor v2".to_string()
        } else if AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED) != 0 {
            "Unaware (GDI scaled)".to_string()
        } else {
            match GetAwarenessFromDpiAwarenessContext(context) {
                0 => "Unaware",
                1 => "System aware",
                2 => "Per-monitor v1",
                _ => "Unknown",
            }
            .to_string()
        };
        let mut process = 0;
        if GetProcessDpiAwareness(null_mut(), &mut process) == 0 {
            let text = match process {
                0 => "unaware".to_string(),
                1 => "system aware".to_string(),
                2 => "per-monitor aware".to_string(),
                other => other.to_string(),
            };
            name.push_str(&format!(" (process: {text})"));
        }
        name
    }
}

fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

fn physical_cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetPhysicalCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

fn window_bounds(hwnd: HWND) -> Option<Rect> {
    let mut r: RECT = unsafe { zeroed() };
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then(|| rect(&r))
}

/// `GetTaskbar`.
fn taskbar() -> Option<Taskbar> {
    let mut data: APPBARDATA = unsafe { zeroed() };
    data.cbSize = size_of::<APPBARDATA>() as u32;
    if unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) } == 0 {
        return None;
    }
    let mut state: APPBARDATA = unsafe { zeroed() };
    state.cbSize = size_of::<APPBARDATA>() as u32;
    let auto_hide = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut state) } & ABS_AUTOHIDE != 0;
    Some(Taskbar { edge: data.uEdge, bounds: rect(&data.rc), auto_hide })
}

/// `GetSecondaryTaskbars`: the visible taskbars on the other monitors.
fn secondary_taskbars() -> Vec<Rect> {
    let class = wide("Shell_SecondaryTrayWnd");
    let mut out = Vec::new();
    let mut window: HWND = null_mut();
    loop {
        window = unsafe { FindWindowExW(null_mut(), window, class.as_ptr(), null()) };
        if window.is_null() {
            break;
        }
        if unsafe { IsWindowVisible(window) } != 0
            && let Some(r) = window_bounds(window)
        {
            out.push(r);
        }
    }
    out
}

/// `DisplayConfigGetDeviceInfo` on a whole request packet: Windows writes past the header into the packet.
unsafe fn device_info<T>(packet: &mut T) -> i32 {
    unsafe { DisplayConfigGetDeviceInfo((packet as *mut T).cast::<DISPLAYCONFIG_DEVICE_INFO_HEADER>()) }
}

fn header(kind: i32, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

/// `DisplayConfigHelper.GetDisplayTargets`: the active display paths, with the monitor's name, connection, refresh
/// rate and colour state.
fn display_targets() -> Vec<DisplayTarget> {
    let mut targets = Vec::new();
    unsafe {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) != 0 {
            return targets;
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); path_count as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); mode_count as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), null_mut()) != 0 {
            return targets;
        }
        for path in paths.iter().take(path_count as usize) {
            let t = &path.targetInfo;
            let mut target = DisplayTarget {
                output_technology: dd::output_technology_name(t.outputTechnology as u32),
                refresh_rate: if t.refreshRate.Denominator > 0 { t.refreshRate.Numerator as f64 / t.refreshRate.Denominator as f64 } else { 0.0 },
                ..Default::default()
            };

            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
            source.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                path.sourceInfo.adapterId,
                path.sourceInfo.id,
            );
            if device_info(&mut source) == 0 {
                target.source_device_name = from_wide(&source.viewGdiDeviceName);
            }

            let mut name: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
            name.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(), t.adapterId, t.id);
            if device_info(&mut name) == 0 {
                target.friendly_name = from_wide(&name.monitorFriendlyDeviceName);
            }

            let mut color: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = zeroed();
            color.header =
                header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(), t.adapterId, t.id);
            if device_info(&mut color) == 0 {
                let value = color.Anonymous.value;
                target.advanced_color_supported = value & 0x1 != 0;
                target.advanced_color_enabled = value & 0x2 != 0;
                target.bits_per_color_channel = color.bitsPerColorChannel;
            }

            let mut white: DISPLAYCONFIG_SDR_WHITE_LEVEL = zeroed();
            white.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(), t.adapterId, t.id);
            if device_info(&mut white) == 0 && white.SDRWhiteLevel > 0 {
                // SDRWhiteLevel is in thousandths of 80 nits.
                target.sdr_white_level_nits = white.SDRWhiteLevel * 80 / 1000;
            }
            targets.push(target);
        }
    }
    targets
}
