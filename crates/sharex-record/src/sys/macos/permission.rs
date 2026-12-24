//! Camera and microphone permission (TCC) checks before a native recording opens the device.
//!
//! ScreenCaptureKit waits on an unanswered or refused microphone permission until our completion timeout (#1791),
//! and macOS quits an app that opens the camera without `NSCameraUsageDescription` (#1792). So the recorder asks
//! here first, on its worker thread, and fails with a message that says what to change.

use super::config::{CaptureAccess, CaptureMedia, capture_access};
use anyhow::{Result, anyhow, bail};
use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_foundation::NSString;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

/// How long to wait for an answer: macOS may queue the prompt behind the requests of other apps (#1909).
const PROMPT_TIMEOUT: Duration = Duration::from_secs(15);

/// Makes sure ShareX may open `media`, asking the user when macOS hasn't asked yet.
///
/// Blocks until the prompt is answered (up to [`PROMPT_TIMEOUT`]), so call it off the main thread.
pub fn ensure_capture_access(media: CaptureMedia) -> Result<()> {
    let media_type = match media {
        CaptureMedia::Camera => unsafe { AVMediaTypeVideo },
        CaptureMedia::Microphone => unsafe { AVMediaTypeAudio },
    }
    .ok_or_else(|| anyhow!("AVFoundation has no media type for the {}.", media.label()))?;

    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) }.0;
    let (in_bundle, has_usage_description) =
        main_bundle_has_info_key(media.usage_description_key());
    log::info!(
        "{} permission: status {status}, in bundle {in_bundle}, usage description {has_usage_description}",
        media.label()
    );
    match capture_access(media, status, in_bundle, has_usage_description) {
        CaptureAccess::Granted => Ok(()),
        CaptureAccess::Refuse(message) => bail!(message),
        CaptureAccess::Ask => {
            let (tx, rx) = mpsc::sync_channel::<bool>(1);
            let tx = Mutex::new(Some(tx));
            let block = RcBlock::new(move |granted: Bool| {
                if let Some(sender) = tx.lock().unwrap().take() {
                    let _ = sender.send(granted.as_bool());
                }
            });
            unsafe {
                AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &block)
            };
            match rx.recv_timeout(PROMPT_TIMEOUT) {
                Ok(true) => Ok(()),
                Ok(false) => bail!(media.denied_message()),
                Err(_) => bail!(
                    "macOS's {} permission prompt wasn't answered within {} seconds.",
                    media.label(),
                    PROMPT_TIMEOUT.as_secs()
                ),
            }
        }
    }
}

/// Whether ShareX runs from an app bundle, and whether that bundle's Info.plist has `key`.
fn main_bundle_has_info_key(key: &str) -> (bool, bool) {
    let Some(cls) = AnyClass::get(c"NSBundle") else {
        return (false, false);
    };
    let bundle: Option<Retained<AnyObject>> = unsafe { msg_send![cls, mainBundle] };
    let Some(bundle) = bundle else {
        return (false, false);
    };
    let identifier: Option<Retained<AnyObject>> = unsafe { msg_send![&*bundle, bundleIdentifier] };
    let ns_key = NSString::from_str(key);
    let value: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*bundle, objectForInfoDictionaryKey: &*ns_key] };
    (identifier.is_some(), value.is_some())
}
