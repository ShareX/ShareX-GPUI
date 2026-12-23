//! macOS CoreAudio HAL endpoint enumeration, `CMSampleBuffer` -> [`AudioMixer`] bridge,
//! and `AVCaptureSession` microphone capture fallback for macOS 13–14.

use super::config::{
    CaptureMedia, MacOsVersion, PcmFormatSpec, PcmSampleKind, convert_pcm_to_stereo_f32_48k,
};
use super::permission::ensure_capture_access;
use crate::{AudioDevice, AudioMixer, RecordingClock};
use anyhow::{Result, anyhow, bail};
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate,
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput,
    AVCaptureDevicePosition, AVCaptureDeviceType, AVCaptureDeviceTypeExternal,
    AVCaptureDeviceTypeMicrophone, AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio,
};
// The names of macOS 13, where the ones above don't exist yet.
#[allow(deprecated)]
use objc2_av_foundation::{AVCaptureDeviceTypeBuiltInMicrophone, AVCaptureDeviceTypeExternalUnknown};
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyIsHidden, kAudioDevicePropertyStreams,
    kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyName,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSProcessInfo, NSString};
use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;

/// Returns the running macOS version via `NSProcessInfo.processInfo.operatingSystemVersion`.
pub fn current_macos_version() -> MacOsVersion {
    let info = NSProcessInfo::processInfo();
    let ver = info.operatingSystemVersion();
    MacOsVersion::new(ver.majorVersion, ver.minorVersion, ver.patchVersion)
}

/// Lists active CoreAudio output devices (system audio endpoints).
pub fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    Ok(enumerate_coreaudio_devices(kAudioObjectPropertyScopeOutput))
}

/// Lists active microphone input devices via CoreAudio HAL, falling back to
/// `AVCaptureDeviceDiscoverySession` when CoreAudio reports no input endpoints.
pub fn list_microphones() -> Result<Vec<AudioDevice>> {
    let mut devices = enumerate_coreaudio_devices(kAudioObjectPropertyScopeInput);
    if devices.is_empty() {
        devices = enumerate_avcapture_microphones();
    }
    Ok(devices)
}

/// Resolves the default CoreAudio output endpoint.
pub fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    Ok(default_coreaudio_device(
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeOutput,
    ))
}

/// Resolves the default CoreAudio input (microphone) endpoint.
pub fn default_microphone() -> Result<Option<AudioDevice>> {
    if let Some(dev) = default_coreaudio_device(
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeInput,
    ) {
        return Ok(Some(dev));
    }
    let media_type = unsafe { AVMediaTypeAudio };
    if let Some(media) = media_type
        && let Some(dev) = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media) }
    {
        let id = unsafe { dev.uniqueID().to_string() };
        let name = unsafe { dev.localizedName().to_string() };
        if !id.is_empty() {
            return Ok(Some(AudioDevice { id, name }));
        }
    }
    Ok(None)
}

fn enumerate_coreaudio_devices(scope: AudioObjectPropertyScope) -> Vec<AudioDevice> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut data_size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut data_size),
        )
    };
    if status != 0 || data_size < size_of::<AudioObjectID>() as u32 {
        return Vec::new();
    }

    let count = (data_size as usize) / size_of::<AudioObjectID>();
    let mut ids = vec![0 as AudioObjectID; count];
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut data_size),
            NonNull::new(ids.as_mut_ptr() as *mut c_void).unwrap(),
        )
    };
    if status != 0 {
        return Vec::new();
    }

    let mut out = Vec::new();
    for id in ids {
        if id == 0 || is_device_hidden(id) || !device_has_streams_in_scope(id, scope) {
            continue;
        }
        if let Some(dev) = read_coreaudio_device(id) {
            out.push(dev);
        }
    }
    out
}

fn default_coreaudio_device(
    selector: u32,
    scope: AudioObjectPropertyScope,
) -> Option<AudioDevice> {
    let addr = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut device_id: AudioObjectID = 0;
    let mut size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(&mut device_id as *mut AudioObjectID as *mut c_void).unwrap(),
        )
    };
    if status != 0 || device_id == 0 || !device_has_streams_in_scope(device_id, scope) {
        return None;
    }
    read_coreaudio_device(device_id)
}

fn device_has_streams_in_scope(device_id: AudioObjectID, scope: AudioObjectPropertyScope) -> bool {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyStreams,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    status == 0 && size > 0
}

fn is_device_hidden(device_id: AudioObjectID) -> bool {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyIsHidden,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut hidden: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(&mut hidden as *mut u32 as *mut c_void).unwrap(),
        )
    };
    status == 0 && hidden != 0
}

fn read_coreaudio_device(device_id: AudioObjectID) -> Option<AudioDevice> {
    let uid = read_device_cfstring(device_id, kAudioDevicePropertyDeviceUID)?;
    if uid.trim().is_empty() {
        return None;
    }
    let name = read_device_cfstring(device_id, kAudioObjectPropertyName)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uid.clone());
    Some(AudioDevice { id: uid, name })
}

fn read_device_cfstring(device_id: AudioObjectID, selector: u32) -> Option<String> {
    let addr = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut cf_ptr: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(&mut cf_ptr as *mut *const CFString as *mut c_void).unwrap(),
        )
    };
    if status != 0 {
        return None;
    }
    let nn = NonNull::new(cf_ptr as *mut CFString)?;
    // SAFETY: CoreAudio `AudioObjectGetPropertyData` returns a +1 owned `CFStringRef`.
    let retained = unsafe { CFRetained::from_raw(nn) };
    Some(retained.to_string())
}

fn enumerate_avcapture_microphones() -> Vec<AudioDevice> {
    let Some(media) = (unsafe { AVMediaTypeAudio }) else {
        return Vec::new();
    };
    let ver = current_macos_version();
    let types: Retained<NSArray<AVCaptureDeviceType>> = if ver.supports_modern_capture_device_types() {
        let mic = unsafe { AVCaptureDeviceTypeMicrophone };
        let ext = unsafe { AVCaptureDeviceTypeExternal };
        NSArray::from_slice(&[mic, ext])
    } else {
        #[allow(deprecated)]
        let mic = unsafe { AVCaptureDeviceTypeBuiltInMicrophone };
        #[allow(deprecated)]
        let ext = unsafe { AVCaptureDeviceTypeExternalUnknown };
        NSArray::from_slice(&[mic, ext])
    };

    let session = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            Some(media),
            AVCaptureDevicePosition::Unspecified,
        )
    };
    let devices = unsafe { session.devices() };
    let count = devices.count();
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let dev = devices.objectAtIndex(i);
        let id = unsafe { dev.uniqueID().to_string() };
        let name = unsafe { dev.localizedName().to_string() };
        if !id.is_empty() {
            out.push(AudioDevice { id, name });
        }
    }
    out
}

/// Extracts PCM samples from a CoreMedia audio `CMSampleBuffer` (from `SCStream` or
/// `AVCaptureAudioDataOutput`) and mixes them into [`AudioMixer`].
pub fn feed_audio_sample_buffer(
    sample_buffer: &CMSampleBuffer,
    source: usize,
    gain: f32,
    mixer: &AudioMixer,
) {
    let frame_count = unsafe { sample_buffer.num_samples() };
    if frame_count <= 0 {
        return;
    }
    let frame_count = frame_count as usize;

    let Some(fmt_desc) = (unsafe { sample_buffer.format_description() }) else {
        return;
    };
    let asbd_ptr = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&fmt_desc) };
    if asbd_ptr.is_null() {
        return;
    }
    // SAFETY: `asbd_ptr` is owned by `fmt_desc`, which remains alive for the rest of this function.
    let asbd = unsafe { *asbd_ptr };
    if asbd.mFormatID != kAudioFormatLinearPCM || asbd.mChannelsPerFrame == 0 {
        return;
    }

    let is_float = (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0;
    let is_signed = (asbd.mFormatFlags & kAudioFormatFlagIsSignedInteger) != 0;
    let is_non_interleaved = (asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;

    let sample_kind = if is_float && asbd.mBitsPerChannel == 32 {
        PcmSampleKind::Float32
    } else if is_signed && asbd.mBitsPerChannel == 16 {
        PcmSampleKind::Int16
    } else if is_signed && asbd.mBitsPerChannel == 32 {
        PcmSampleKind::Int32
    } else {
        return;
    };

    // Query required byte size for the variable-length `AudioBufferList`.
    let mut needed_size: usize = 0;
    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            &mut needed_size,
            null_mut(),
            0,
            None,
            None,
            0,
            null_mut(),
        )
    };
    if status != 0 || needed_size < size_of::<AudioBufferList>() {
        return;
    }

    // Allocate an appropriately aligned buffer for `AudioBufferList`.
    let word_count = needed_size.div_ceil(align_of::<AudioBufferList>().max(size_of::<u64>()));
    let mut storage = vec![0u64; word_count];
    let list_ptr = storage.as_mut_ptr() as *mut AudioBufferList;
    let mut block_ptr: *mut CMBlockBuffer = null_mut();

    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            null_mut(),
            list_ptr,
            storage.len() * size_of::<u64>(),
            None,
            None,
            0,
            &mut block_ptr,
        )
    };
    if status != 0 {
        return;
    }
    // Retain ownership of `block_ptr` so CoreMedia releases it when `_block_guard` drops.
    let _block_guard = NonNull::new(block_ptr).map(|nn| unsafe { CFRetained::from_raw(nn) });

    // SAFETY: `list_ptr` was populated by CoreMedia with `mNumberBuffers` valid `AudioBuffer`s.
    let num_buffers = unsafe { (*list_ptr).mNumberBuffers as usize };
    if num_buffers == 0 {
        return;
    }
    let buffers_ptr = unsafe { std::ptr::addr_of!((*list_ptr).mBuffers) as *const AudioBuffer };
    let buffers = unsafe { std::slice::from_raw_parts(buffers_ptr, num_buffers) };

    let mut planes: Vec<&[u8]> = Vec::with_capacity(num_buffers);
    for buf in buffers {
        if buf.mData.is_null() || buf.mDataByteSize == 0 {
            continue;
        }
        // SAFETY: `mData` points into the retained `CMBlockBuffer` for `mDataByteSize` bytes.
        planes.push(unsafe {
            std::slice::from_raw_parts(buf.mData as *const u8, buf.mDataByteSize as usize)
        });
    }
    if planes.is_empty() {
        return;
    }

    let spec = PcmFormatSpec {
        sample_rate: asbd.mSampleRate,
        channels: asbd.mChannelsPerFrame as usize,
        sample_kind,
        is_non_interleaved,
    };
    let stereo = convert_pcm_to_stereo_f32_48k(spec, &planes, frame_count);
    let out_frames = stereo.len() / AudioMixer::CHANNELS;
    if out_frames == 0 {
        return;
    }

    // The block's first sample is as much older than now as the block is long.
    let first_ns = RecordingClock::now_ns().saturating_sub(AudioMixer::frames_to_ns(out_frames as i64));
    mixer.write(
        source,
        first_ns,
        out_frames,
        &stereo,
        gain,
        false,
    );
}

struct MicDelegateIvars {
    mixer: Arc<AudioMixer>,
    gain: f32,
}

define_class!(
    // SAFETY:
    // - `NSObject` has no subclassing requirements.
    // - `ShareXMacMicDelegate` does not implement custom `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "ShareXMacMicDelegate"]
    #[ivars = MicDelegateIvars]
    struct ShareXMacMicDelegate;

    unsafe impl NSObjectProtocol for ShareXMacMicDelegate {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for ShareXMacMicDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn did_output_sample_buffer(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let ivars = self.ivars();
            feed_audio_sample_buffer(
                sample_buffer,
                AudioMixer::SOURCE_MICROPHONE,
                ivars.gain,
                &ivars.mixer,
            );
        }
    }
);

impl ShareXMacMicDelegate {
    fn new(mixer: Arc<AudioMixer>, gain: f32) -> Retained<Self> {
        let this = Self::alloc().set_ivars(MicDelegateIvars { mixer, gain });
        unsafe { msg_send![super(this), init] }
    }
}

/// Microphone capture via `AVCaptureSession` (used on macOS 13–14 where `SCStream` does not yet
/// provide native `captureMicrophone`).
pub struct AvCaptureMicSession {
    session: Retained<AVCaptureSession>,
    _delegate: Retained<ShareXMacMicDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
    running: bool,
}

// SAFETY: `AVCaptureSession` start/stop/teardown is controlled exclusively from the recorder thread.
unsafe impl Send for AvCaptureMicSession {}

impl AvCaptureMicSession {
    pub fn new(device_id: Option<&str>, gain: f32, mixer: Arc<AudioMixer>) -> Result<Self> {
        let media = unsafe { AVMediaTypeAudio }
            .ok_or_else(|| anyhow!("AVMediaTypeAudio is unavailable."))?;

        ensure_capture_access(CaptureMedia::Microphone)?;

        let device = if let Some(uid) = device_id.filter(|s| !s.trim().is_empty()) {
            let ns_uid = NSString::from_str(uid);
            unsafe { AVCaptureDevice::deviceWithUniqueID(&ns_uid) }
                .or_else(|| unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media) })
        } else {
            unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media) }
        }
        .ok_or_else(|| anyhow!("No microphone device is available for capture."))?;

        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|e| anyhow!("Opening microphone input failed: {}", e.localizedDescription()))?;

        let session = unsafe { AVCaptureSession::new() };
        let output = unsafe { AVCaptureAudioDataOutput::new() };

        // Request 48 kHz stereo float32 interleaved PCM so conversion is zero-resample.
        let k_format = NSString::from_str("AVFormatIDKey");
        let k_rate = NSString::from_str("AVSampleRateKey");
        let k_ch = NSString::from_str("AVNumberOfChannelsKey");
        let k_depth = NSString::from_str("AVLinearPCMBitDepthKey");
        let k_float = NSString::from_str("AVLinearPCMIsFloatKey");
        let k_be = NSString::from_str("AVLinearPCMIsBigEndianKey");
        let k_ni = NSString::from_str("AVLinearPCMIsNonInterleaved");

        let v_format: Retained<AnyObject> =
            NSNumber::numberWithUnsignedInt(kAudioFormatLinearPCM).into();
        let v_rate: Retained<AnyObject> =
            NSNumber::numberWithDouble(AudioMixer::SAMPLE_RATE as f64).into();
        let v_ch: Retained<AnyObject> =
            NSNumber::numberWithUnsignedInt(AudioMixer::CHANNELS as u32).into();
        let v_depth: Retained<AnyObject> = NSNumber::numberWithInt(32).into();
        let v_float: Retained<AnyObject> = NSNumber::numberWithBool(true).into();
        let v_be: Retained<AnyObject> = NSNumber::numberWithBool(false).into();
        let v_ni: Retained<AnyObject> = NSNumber::numberWithBool(false).into();

        let settings = NSDictionary::from_retained_objects(
            &[
                &*k_format, &*k_rate, &*k_ch, &*k_depth, &*k_float, &*k_be, &*k_ni,
            ],
            &[v_format, v_rate, v_ch, v_depth, v_float, v_be, v_ni],
        );

        let delegate = ShareXMacMicDelegate::new(mixer, gain);
        let queue = DispatchQueue::new("com.sharex.record.mic", DispatchQueueAttr::SERIAL);

        unsafe {
            output.setAudioSettings(Some(&settings));
            let proto = ProtocolObject::from_ref(&*delegate);
            output.setSampleBufferDelegate_queue(Some(proto), Some(&queue));

            session.beginConfiguration();
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                bail!("AVCaptureSession cannot add microphone input.");
            }
            session.addInput(&input);
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                bail!("AVCaptureSession cannot add microphone audio output.");
            }
            session.addOutput(&output);
            session.commitConfiguration();
        }

        Ok(Self {
            session,
            _delegate: delegate,
            _queue: queue,
            running: false,
        })
    }

    pub fn start(&mut self) -> Result<()> {
        if !self.running {
            unsafe { self.session.startRunning() };
            self.running = true;
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        if self.running {
            unsafe { self.session.stopRunning() };
            self.running = false;
        }
    }
}

impl Drop for AvCaptureMicSession {
    fn drop(&mut self) {
        self.stop();
    }
}
