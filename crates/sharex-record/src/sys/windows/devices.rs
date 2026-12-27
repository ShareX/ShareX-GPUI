//! Windows COM/MF lifecycle guards, QPC clock alignment, window exclusion, and device enumeration.

use super::layout::hns_to_ns;
use crate::{AudioDevice, CameraDevice, RecordingClock};
use anyhow::{Context, Result, bail};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCapture, eCommunications, eMultimedia, eRender,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFDXGIDeviceManager, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_VERSION, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFEnumDeviceSources, MFSTARTUP_LITE, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};
use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
use windows_core::{GUID, PWSTR};

/// Marks a Windows `HWND` with `WDA_EXCLUDEFROMCAPTURE` so ShareX's recorder bar and region
/// border windows never appear inside captured video or screenshots.
pub fn exclude_window_from_capture(hwnd: isize) -> Result<()> {
    if hwnd == 0 {
        bail!("Cannot exclude a null window handle from capture.");
    }
    unsafe {
        SetWindowDisplayAffinity(HWND(hwnd as *mut c_void), WDA_EXCLUDEFROMCAPTURE)
            .context("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed")
    }
}

/// RAII guard for COM initialization on the current thread.
/// Accepts `RPC_E_CHANGED_MODE` when `allow_existing_apartment` is true (e.g. device listing on a UI STA thread).
pub(crate) struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub(crate) fn init_mta(allow_existing_apartment: bool) -> Result<Self> {
        // Kept for as long as the process runs: when the last apartment of a process goes, COM unloads the libraries of the
        // Windows Runtime classes, whose factories `windows-rs` keeps, and the next recording would call into nothing. The
        // app's window thread has an apartment of its own, but nothing here says that there is one.
        static MTA: OnceLock<()> = OnceLock::new();
        MTA.get_or_init(|| {
            if let Err(err) = unsafe { CoIncrementMTAUsage() } {
                log::debug!("CoIncrementMTAUsage failed: {err}");
            }
        });
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { should_uninit: true })
        } else if allow_existing_apartment && hr == RPC_E_CHANGED_MODE {
            Ok(Self { should_uninit: false })
        } else {
            Err(windows_core::Error::from(hr)).context("CoInitializeEx(COINIT_MULTITHREADED) failed")
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// RAII guard for `MFStartup` / `MFShutdown`.
pub(crate) struct MfGuard;

impl MfGuard {
    pub(crate) fn startup() -> Result<Self> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.context("MFStartup failed")?;
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

/// Keeps short waits short while it lives. Windows 11 goes back to waits of 15.6 ms and more in a process none of whose
/// windows can be seen (a full screen program covers them), whatever timer resolution the process asked for. Windows'
/// software encoder waits so between frames, and fell to 16 frames a second then.
pub(crate) struct SteadyTimers;

/// How many recordings need them.
static STEADY_TIMERS: Mutex<u32> = Mutex::new(0);

impl SteadyTimers {
    pub(crate) fn keep() -> Self {
        let mut users = STEADY_TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        *users += 1;
        if *users == 1 {
            unsafe { timeBeginPeriod(1) };
            set_power_throttling(PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION);
        }
        Self
    }
}

impl Drop for SteadyTimers {
    fn drop(&mut self) {
        let mut users = STEADY_TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        *users -= 1;
        if *users == 0 {
            // Windows decides again.
            set_power_throttling(0);
            unsafe { timeEndPeriod(1) };
        }
    }
}

/// Turns the power savings in `never` off for this process and leaves the others to Windows. Versions of Windows that
/// don't know one of them refuse, and don't have it.
fn set_power_throttling(never: u32) {
    let state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: never, StateMask: 0 };
    let size = std::mem::size_of_val(&state) as u32;
    // SAFETY: `state` is what this class takes, and lives through the call.
    if let Err(err) = unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), size) } {
        log::debug!("SetProcessInformation(ProcessPowerThrottling): {err}");
    }
}

/// Converts a 100-nanosecond QPC timestamp (from WGC `SystemRelativeTime` or WASAPI `QPCPosition`)
/// onto [`RecordingClock::now_ns`]'s process-local nanosecond epoch.
pub(crate) fn qpc_hns_to_clock_ns(qpc_hns: i64) -> i64 {
    static QPC_OFFSET_NS: OnceLock<i64> = OnceLock::new();
    let offset = *QPC_OFFSET_NS.get_or_init(|| {
        let mut freq = 0i64;
        let mut counter = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
            let _ = QueryPerformanceCounter(&mut counter);
        }
        let now_ns = RecordingClock::now_ns();
        let qpc_ns = if freq > 0 {
            ((counter as i128) * 1_000_000_000 / (freq as i128)) as i64
        } else {
            now_ns
        };
        now_ns.saturating_sub(qpc_ns)
    });
    hns_to_ns(qpc_hns).saturating_add(offset)
}

/// Reads a `PWSTR` returned by a COM method and frees it with `CoTaskMemFree`.
pub(crate) unsafe fn pwstr_to_string_and_free(pwstr: PWSTR) -> String {
    if pwstr.is_null() {
        return String::new();
    }
    let result = unsafe { pwstr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
    result
}

/// An empty Media Foundation attribute store with room for `count` attributes.
pub(crate) fn create_attributes(count: u32) -> Result<IMFAttributes> {
    let mut attrs = None;
    unsafe { MFCreateAttributes(&mut attrs, count) }.context("MFCreateAttributes failed")?;
    attrs.context("MFCreateAttributes returned null")
}

/// A DXGI device manager through which Media Foundation uses `device`.
pub(crate) fn create_device_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let mut reset_token = 0u32;
    let mut manager = None;
    unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager) }.context("MFCreateDXGIDeviceManager failed")?;
    let manager = manager.context("MFCreateDXGIDeviceManager returned null")?;
    unsafe { manager.ResetDevice(device, reset_token) }.context("IMFDXGIDeviceManager::ResetDevice failed")?;
    Ok(manager)
}

/// Reads a Media Foundation string attribute (`GetAllocatedString`) safely.
pub(crate) fn mf_get_string(attrs: &IMFAttributes, key: &GUID) -> Result<String> {
    let mut raw = PWSTR::null();
    let mut len = 0u32;
    unsafe { attrs.GetAllocatedString(key, &mut raw, &mut len) }?;
    Ok(unsafe { pwstr_to_string_and_free(raw) })
}

/// Enumerates all active audio output endpoints usable for WASAPI loopback capture.
pub(crate) fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    list_audio_devices(eRender)
}

/// Enumerates all active microphone / audio capture endpoints.
pub(crate) fn list_microphones() -> Result<Vec<AudioDevice>> {
    list_audio_devices(eCapture)
}

/// Resolves the default system audio output endpoint (`eRender` + `eMultimedia`).
pub(crate) fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    default_audio_device(eRender)
}

/// Resolves the default microphone (`eCapture` + `eCommunications`, falling back to `eMultimedia`).
pub(crate) fn default_microphone() -> Result<Option<AudioDevice>> {
    default_audio_device(eCapture)
}

pub(crate) fn create_mm_enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .context("creating Windows IMMDeviceEnumerator")
}

fn read_audio_device(endpoint: &IMMDevice) -> Result<AudioDevice> {
    let id_ptr = unsafe { endpoint.GetId() }.context("IMMDevice::GetId failed")?;
    let id = unsafe { pwstr_to_string_and_free(id_ptr) };
    let store =
        unsafe { endpoint.OpenPropertyStore(STGM_READ) }.context("OpenPropertyStore failed")?;
    let value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }
        .context("reading PKEY_Device_FriendlyName")?;
    let name = match unsafe { PropVariantToStringAlloc(&value) } {
        Ok(pwstr) => unsafe { pwstr_to_string_and_free(pwstr) },
        Err(_) => String::new(),
    };
    Ok(AudioDevice { id, name })
}

fn default_audio_device(flow: EDataFlow) -> Result<Option<AudioDevice>> {
    let _com = ComGuard::init_mta(true)?;
    let enumerator = create_mm_enumerator()?;
    let endpoint = default_endpoint(&enumerator, flow);
    Ok(endpoint.ok().and_then(|endpoint| read_audio_device(&endpoint).ok()))
}

/// The default endpoint: the one for multimedia, and for a microphone the one for communications if there is one.
pub(crate) fn default_endpoint(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> windows_core::Result<IMMDevice> {
    let endpoint = |role| unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) };
    if flow == eCapture { endpoint(eCommunications).or_else(|_| endpoint(eMultimedia)) } else { endpoint(eMultimedia) }
}

fn list_audio_devices(flow: EDataFlow) -> Result<Vec<AudioDevice>> {
    let _com = ComGuard::init_mta(true)?;
    let enumerator = create_mm_enumerator()?;
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
        .context("IMMDeviceEnumerator::EnumAudioEndpoints failed")?;
    let count = unsafe { collection.GetCount() }.context("IMMDeviceCollection::GetCount failed")?;
    let mut devices = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(endpoint) = unsafe { collection.Item(idx) }
            && let Ok(dev) = read_audio_device(&endpoint)
        {
            devices.push(dev);
        }
    }
    Ok(devices)
}

/// Enumerates video capture devices via Media Foundation (`MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID`).
pub(crate) fn enum_video_device_activates() -> Result<Vec<IMFActivate>> {
    let attrs = create_attributes(1)?;
    unsafe {
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .context("setting MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE")?;

    let mut raw_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe { MFEnumDeviceSources(&attrs, &mut raw_ptr, &mut count) }
        .context("MFEnumDeviceSources failed")?;

    let mut result = Vec::with_capacity(count as usize);
    if !raw_ptr.is_null() {
        for i in 0..count as usize {
            let item = unsafe { std::ptr::read(raw_ptr.add(i)) };
            if let Some(activate) = item {
                result.push(activate);
            }
        }
        unsafe { CoTaskMemFree(Some(raw_ptr as *const c_void)) };
    }
    Ok(result)
}

/// Lists available Windows webcams using persistent Media Foundation symbolic links as IDs.
pub(crate) fn list_cameras() -> Result<Vec<CameraDevice>> {
    let _com = ComGuard::init_mta(true)?;
    let _mf = MfGuard::startup()?;
    let activates = enum_video_device_activates()?;
    let mut cameras = Vec::with_capacity(activates.len());
    for activate in activates {
        let attrs: IMFAttributes = activate.into();
        if let (Ok(id), Ok(name)) = (
            mf_get_string(&attrs, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK),
            mf_get_string(&attrs, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME),
        ) {
            cameras.push(CameraDevice { id, name });
        }
    }
    Ok(cameras)
}
