//! Keeping Windows awake during a recording.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest};
use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
use windows_core::{HSTRING, PWSTR};

/// `POWER_REQUEST_CONTEXT_VERSION`.
const CONTEXT_VERSION: u32 = 0;

/// A power request for the display and the system (`powercfg /requests` lists it), which ends with its handle.
pub(crate) struct KeepAwake(HANDLE);

impl KeepAwake {
    pub(crate) fn start(reason: &str) -> anyhow::Result<Self> {
        let reason = HSTRING::from(reason);
        let context = REASON_CONTEXT {
            Version: CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(reason.as_ptr().cast_mut()) },
        };
        // SAFETY: Windows only reads the text, which lives through the call.
        let request = Self(unsafe { PowerCreateRequest(&context) }?);
        for kind in [PowerRequestDisplayRequired, PowerRequestSystemRequired] {
            // SAFETY: the request made above.
            unsafe { PowerSetRequest(request.0, kind) }?;
        }
        Ok(request)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: the handle is this request's own.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
