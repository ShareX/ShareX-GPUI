//! Windows and macOS show ShareX's own notification window, so there is no desktop notification sender here.

use super::DesktopNotification;

/// Not used on this system: returns false and never calls `on_action`.
pub fn send(_notification: DesktopNotification<'_>, _on_action: impl FnOnce(Option<String>) + Send + 'static) -> bool {
    false
}
