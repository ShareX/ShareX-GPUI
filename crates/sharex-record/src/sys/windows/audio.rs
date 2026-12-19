//! WASAPI shared-mode system loopback and microphone capture feeding [`AudioMixer`].

use super::devices::{ComGuard, qpc_hns_to_clock_ns};
use super::layout::wasapi_capture_format_params;
use crate::{AudioMixer, RecordingClock, RecordingOptions};
use anyhow::{Context, Result, anyhow, bail};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient3, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture,
    eCommunications, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForMultipleObjects,
};
use windows_core::{GUID, HSTRING, w};

/// `AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE`: the loopback capture's session is hidden from the Windows volume mixer, so muting
/// ShareX there never silences the captured system audio.
const AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE: u32 = windows::Win32::Media::Audio::AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE;

/// Thin `Send` wrapper for Win32 `HANDLE` owned by `WasapiCapture`.
struct OwnedEvent(HANDLE);

unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    fn new(manual_reset: bool) -> Result<Self> {
        let handle = unsafe { CreateEventW(None, manual_reset, false, None) }
            .context("CreateEventW failed")?;
        Ok(Self(handle))
    }

    fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct Endpoint {
    client: IAudioClient3,
    capture: IAudioCaptureClient,
    ready: OwnedEvent,
    source: usize,
    gain: f32,
    started: bool,
    next_packet_ns: i64,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if self.started {
            let _ = unsafe { self.client.Stop() };
        }
    }
}

/// Dedicated event-driven MTA WASAPI capture session for system loopback + microphone.
pub(crate) struct WasapiCapture {
    stop_event: Arc<OwnedEvent>,
    start_event: Arc<OwnedEvent>,
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiCapture {
    pub(crate) fn new(options: &RecordingOptions, mixer: Arc<AudioMixer>) -> Result<Self> {
        let stop_event = Arc::new(OwnedEvent::new(true)?);
        let start_event = Arc::new(OwnedEvent::new(true)?);
        let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (prep_tx, prep_rx) = mpsc::sync_channel::<Result<()>>(1);

        let cfg = WasapiConfig {
            capture_system_audio: options.capture_system_audio,
            capture_microphone: options.capture_microphone,
            system_audio_device_id: options.system_audio_device_id.clone(),
            microphone_device_id: options.microphone_device_id.clone(),
            system_audio_gain: options.system_audio_gain,
            microphone_gain: options.microphone_gain,
        };
        let t_stop = Arc::clone(&stop_event);
        let t_start = Arc::clone(&start_event);
        let t_fail = Arc::clone(&failure);

        let handle = thread::Builder::new()
            .name("sharex-wasapi-capture".into())
            .spawn(move || {
                run_wasapi_thread(cfg, mixer, t_stop, t_start, t_fail, prep_tx);
            })
            .context("spawning WASAPI capture thread")?;

        let mut cap = Self {
            stop_event,
            start_event,
            failure,
            thread: Some(handle),
        };
        match prep_rx.recv() {
            Ok(Ok(())) => Ok(cap),
            Ok(Err(e)) => {
                cap.stop_and_join();
                Err(e)
            }
            Err(_) => {
                cap.stop_and_join();
                bail!("WASAPI capture thread exited before initialization completed.")
            }
        }
    }

    pub(crate) fn start(&self) {
        self.start_event.set();
    }

    pub(crate) fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap().clone()
    }

    pub(crate) fn stop_and_join(&mut self) {
        self.stop_event.set();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WasapiCapture {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

struct WasapiConfig {
    capture_system_audio: bool,
    capture_microphone: bool,
    system_audio_device_id: Option<String>,
    microphone_device_id: Option<String>,
    system_audio_gain: f32,
    microphone_gain: f32,
}

struct MmcssGuard(HANDLE);

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
        }
    }
}

fn run_wasapi_thread(
    cfg: WasapiConfig,
    mixer: Arc<AudioMixer>,
    stop_event: Arc<OwnedEvent>,
    start_event: Arc<OwnedEvent>,
    failure: Arc<Mutex<Option<String>>>,
    prep_tx: mpsc::SyncSender<Result<()>>,
) {
    let mut prep_tx = Some(prep_tx);
    let result = (|| -> Result<()> {
        let _com = ComGuard::init_mta(false)?;
        let mut task_index = 0u32;
        let _mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task_index) }
            .ok()
            .map(MmcssGuard);

        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .context("creating IMMDeviceEnumerator")?;

        let mut endpoints = Vec::new();
        if cfg.capture_system_audio {
            match open_endpoint(
                &enumerator,
                true,
                cfg.system_audio_device_id.as_deref(),
                cfg.system_audio_gain,
            ) {
                Ok(ep) => endpoints.push(ep),
                Err(err) => {
                    // With no active output device there is no system audio; continue without it.
                    log::warn!("System audio is not available, recording without it: {err:#}");
                }
            }
        }
        if cfg.capture_microphone {
            endpoints.push(open_endpoint(
                &enumerator,
                false,
                cfg.microphone_device_id.as_deref(),
                cfg.microphone_gain,
            )?);
        }

        if let Some(tx) = prep_tx.take() {
            let _ = tx.send(Ok(()));
        }

        let wait_start = [stop_event.raw(), start_event.raw()];
        if unsafe { WaitForMultipleObjects(&wait_start, false, u32::MAX) } == WAIT_OBJECT_0 {
            return Ok(());
        }

        for ep in &mut endpoints {
            unsafe { ep.client.Start() }.context("IAudioClient::Start failed")?;
            ep.started = true;
        }

        let mut wait_handles = Vec::with_capacity(1 + endpoints.len());
        wait_handles.push(stop_event.raw());
        for ep in &endpoints {
            wait_handles.push(ep.ready.raw());
        }

        while unsafe { WaitForMultipleObjects(&wait_handles, false, 100) } != WAIT_OBJECT_0 {
            for ep in &mut endpoints {
                drain_endpoint(ep, &mixer)?;
            }
        }
        for ep in &mut endpoints {
            drain_endpoint(ep, &mixer)?;
        }
        Ok(())
    })();

    if let Err(err) = result {
        let msg = format!("{err:#}");
        *failure.lock().unwrap() = Some(msg.clone());
        if let Some(tx) = prep_tx.take() {
            let _ = tx.send(Err(anyhow!(msg)));
        }
    }
}

fn open_endpoint(
    enumerator: &IMMDeviceEnumerator,
    loopback: bool,
    device_id: Option<&str>,
    gain: f32,
) -> Result<Endpoint> {
    let device: IMMDevice = match device_id.filter(|s| !s.trim().is_empty()) {
        Some(id) => {
            let wid = HSTRING::from(id);
            unsafe { enumerator.GetDevice(&wid) }
                .with_context(|| format!("opening audio device '{id}'"))?
        }
        None => {
            let flow = if loopback { eRender } else { eCapture };
            let primary = if loopback {
                eMultimedia
            } else {
                eCommunications
            };
            match unsafe { enumerator.GetDefaultAudioEndpoint(flow, primary) } {
                Ok(dev) => dev,
                Err(_) if !loopback => unsafe {
                    enumerator.GetDefaultAudioEndpoint(eCapture, eMultimedia)
                }
                .context(
                    "Windows has no available default microphone. Connect or enable a microphone, or turn off microphone recording.",
                )?,
                Err(err) => {
                    return Err(err)
                        .context("Windows has no available default system audio output device.");
                }
            }
        }
    };

    let mut client = activate_audio_client(&device)?;
    let ready = OwnedEvent::new(false)?;

    let params = wasapi_capture_format_params();
    let format = WAVEFORMATEX {
        wFormatTag: params.format_tag,
        nChannels: params.channels,
        nSamplesPerSec: params.sample_rate,
        nAvgBytesPerSec: params.avg_bytes_per_sec,
        nBlockAlign: params.block_align,
        wBitsPerSample: params.bits_per_sample,
        cbSize: 0,
    };

    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        | if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE
        } else {
            0
        };
    let session_guid = if loopback {
        GUID::from_u128(uuid::Uuid::new_v4().as_u128())
    } else {
        GUID::zeroed()
    };

    let mut initialized = false;
    if !loopback {
        let mut default_period = 0u32;
        let mut fundamental_period = 0u32;
        let mut min_period = 0u32;
        let mut max_period = 0u32;
        if unsafe {
            client.GetSharedModeEnginePeriod(
                &format,
                &mut default_period,
                &mut fundamental_period,
                &mut min_period,
                &mut max_period,
            )
        }
        .is_ok()
        {
            // IAudioClient3::InitializeSharedAudioStream only accepts EVENTCALLBACK (not AUTOCONVERTPCM).
            initialized = unsafe {
                client.InitializeSharedAudioStream(
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    min_period,
                    &format,
                    None,
                )
            }
            .is_ok();
            if !initialized {
                // Retry on a fresh client so Windows default-period resampling works for mono/44.1 kHz mics.
                client = activate_audio_client(&device)?;
            }
        }
    }

    if !initialized {
        let session_ptr = if loopback {
            Some(&session_guid as *const GUID)
        } else {
            None
        };
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, session_ptr)
        }
        .context("IAudioClient::Initialize failed")?;
    }

    unsafe { client.SetEventHandle(ready.raw()) }.context("IAudioClient::SetEventHandle failed")?;
    let capture: IAudioCaptureClient =
        unsafe { client.GetService() }.context("IAudioClient::GetService(IAudioCaptureClient)")?;

    Ok(Endpoint {
        client,
        capture,
        ready,
        source: if loopback {
            AudioMixer::SOURCE_SYSTEM
        } else {
            AudioMixer::SOURCE_MICROPHONE
        },
        gain,
        started: false,
        next_packet_ns: 0,
    })
}

fn activate_audio_client(device: &IMMDevice) -> Result<IAudioClient3> {
    unsafe { device.Activate(CLSCTX_INPROC_SERVER, None) }
        .context("IMMDevice::Activate(IAudioClient3) failed")
}

fn drain_endpoint(ep: &mut Endpoint, mixer: &AudioMixer) -> Result<()> {
    loop {
        let available =
            unsafe { ep.capture.GetNextPacketSize() }.context("GetNextPacketSize failed")?;
        if available == 0 {
            return Ok(());
        }
        let mut data_ptr: *mut u8 = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        let mut device_pos = 0u64;
        let mut qpc_pos = 0u64;
        unsafe {
            ep.capture.GetBuffer(
                &mut data_ptr,
                &mut frames,
                &mut flags,
                Some(&mut device_pos),
                Some(&mut qpc_pos),
            )
        }
        .context("IAudioCaptureClient::GetBuffer failed")?;

        if frames == 0 {
            let _ = unsafe { ep.capture.ReleaseBuffer(0) };
            return Ok(());
        }

        let discontinuity = (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32) != 0;
        let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
        let ts_error = (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32) != 0;

        if discontinuity || ts_error {
            mixer.mark_discontinuity();
        }
        let packet_dur_ns = AudioMixer::frames_to_ns(frames as i64);
        let packet_ns = if !ts_error {
            qpc_hns_to_clock_ns(qpc_pos as i64)
        } else if ep.next_packet_ns != 0 {
            ep.next_packet_ns
        } else {
            RecordingClock::now_ns().saturating_sub(packet_dur_ns)
        };
        ep.next_packet_ns = packet_ns.saturating_add(packet_dur_ns);

        if silent || data_ptr.is_null() {
            mixer.write(
                ep.source,
                packet_ns,
                frames as usize,
                &[],
                ep.gain,
                discontinuity,
            );
        } else {
            let samples = unsafe {
                std::slice::from_raw_parts(data_ptr as *const f32, (frames as usize) * 2)
            };
            mixer.write(
                ep.source,
                packet_ns,
                frames as usize,
                samples,
                ep.gain,
                discontinuity,
            );
        }

        unsafe { ep.capture.ReleaseBuffer(frames) }
            .context("IAudioCaptureClient::ReleaseBuffer failed")?;
    }
}
