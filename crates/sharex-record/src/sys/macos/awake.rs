//! Keeping the Mac awake during a recording.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// An activity of the process that keeps the display and the Mac from sleeping, and the process itself out of App Nap,
/// which slows the timers of an app whose windows can't be seen.
pub(crate) struct KeepAwake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl KeepAwake {
    pub(crate) fn start(reason: &str) -> anyhow::Result<Self> {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
        Ok(Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &NSString::from_str(reason))))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: the activity `beginActivityWithOptions:reason:` gave, ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}
