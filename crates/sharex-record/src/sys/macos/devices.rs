//! AVFoundation capture devices: the running macOS version decides which names their types have.

use super::config::MacOsVersion;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDevicePosition, AVCaptureDeviceType,
    AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal, AVCaptureDeviceTypeMicrophone, AVMediaType,
};
// The names of macOS 13, where the new ones don't exist yet.
#[allow(deprecated)]
use objc2_av_foundation::{AVCaptureDeviceTypeBuiltInMicrophone, AVCaptureDeviceTypeExternalUnknown};
use objc2_foundation::{NSArray, NSProcessInfo, NSString};

/// Returns the running macOS version via `NSProcessInfo.processInfo.operatingSystemVersion`.
pub fn current_macos_version() -> MacOsVersion {
    let ver = NSProcessInfo::processInfo().operatingSystemVersion();
    MacOsVersion::new(ver.majorVersion, ver.minorVersion, ver.patchVersion)
}

/// The id and name of every microphone there is.
pub fn list_microphones(media: &AVMediaType) -> Vec<(String, String)> {
    #[allow(deprecated)]
    let microphone = if current_macos_version().supports_modern_capture_device_types() {
        unsafe { AVCaptureDeviceTypeMicrophone }
    } else {
        unsafe { AVCaptureDeviceTypeBuiltInMicrophone }
    };
    list_devices(media, microphone)
}

/// The id and name of every camera there is.
pub fn list_cameras(media: &AVMediaType) -> Vec<(String, String)> {
    list_devices(media, unsafe { AVCaptureDeviceTypeBuiltInWideAngleCamera })
}

fn list_devices(media: &AVMediaType, built_in: &AVCaptureDeviceType) -> Vec<(String, String)> {
    #[allow(deprecated)]
    let external = if current_macos_version().supports_modern_capture_device_types() {
        unsafe { AVCaptureDeviceTypeExternal }
    } else {
        unsafe { AVCaptureDeviceTypeExternalUnknown }
    };
    let session = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &NSArray::from_slice(&[built_in, external]),
            Some(media),
            AVCaptureDevicePosition::Unspecified,
        )
    };
    unsafe { session.devices() }.iter().filter_map(|device| id_and_name(&device)).collect()
}

/// The device's id and name, or none for one without an id.
pub fn id_and_name(device: &AVCaptureDevice) -> Option<(String, String)> {
    let id = unsafe { device.uniqueID().to_string() };
    (!id.is_empty()).then(|| (id, unsafe { device.localizedName().to_string() }))
}

/// The device called `id`, or the default one when there is no such device or `id` names none.
pub fn chosen_or_default(id: Option<&str>, media: &AVMediaType) -> Option<Retained<AVCaptureDevice>> {
    id.filter(|id| !id.trim().is_empty())
        .and_then(|id| unsafe { AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)) })
        .or_else(|| unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media) })
}
