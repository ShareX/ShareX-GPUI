//! Desktop notifications on Linux (`org.freedesktop.Notifications`), sent directly so they carry ShareX's own icon.
//!
//! GPUI's system notification has no icon field, so notification servers fall back to looking the app name up among
//! the installed desktop entries; "ShareX" then finds whatever ShareX is installed (the C# app's entry and its icon).
//! Here the notification names its own: the installed icon's theme name and desktop entry when this install has
//! them, otherwise a PNG file path (the Desktop Notifications spec allows a path for `app_icon`) and the
//! `image-path` hint for servers that only read hints.

use std::path::Path;

/// One notification: title, body, buttons as `(action id, label)`, and the icon file.
pub struct DesktopNotification<'a> {
    pub app_name: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub actions: &'a [(String, String)],
    pub icon: Option<&'a Path>,
    /// The installed icon's theme name (for example `sharex`), used instead of the file when the desktop has it.
    pub icon_name: Option<&'a str>,
    /// The desktop entry's id without `.desktop`, so the server shows this app's icon and not another ShareX's.
    pub desktop_entry: Option<&'a str>,
}

/// The action key the spec reserves for clicking the notification's body.
const DEFAULT_ACTION: &str = "default";

/// Sends `notification` on its own thread and calls `on_action` there when the user acts on it: `None` for a click on
/// the body, `Some(id)` for a button. Nothing is called when it closes without an action. Returns false when the
/// thread could not start; a failure to reach the notification service is logged.
pub fn send(notification: DesktopNotification<'_>, on_action: impl FnOnce(Option<String>) + Send + 'static) -> bool {
    let mut builder = notify_rust::Notification::new();
    builder.appname(notification.app_name).summary(notification.title).body(notification.body).action(DEFAULT_ACTION, DEFAULT_ACTION);
    if let Some(entry) = notification.desktop_entry {
        builder.hint(notify_rust::Hint::DesktopEntry(entry.to_string()));
    }
    if let Some(name) = notification.icon_name {
        builder.icon(name);
    } else if let Some(icon) = notification.icon.and_then(|p| p.to_str()) {
        builder.icon(icon).hint(notify_rust::Hint::ImagePath(icon.to_string()));
    }
    for (id, label) in notification.actions {
        builder.action(id, label);
    }
    let built = builder.finalize();
    std::thread::Builder::new()
        .name("desktop-notification".into())
        .spawn(move || match built.show() {
            Ok(handle) => {
                let mut on_action = Some(on_action);
                handle.wait_for_action(|action| {
                    if action == "__closed" {
                        return;
                    }
                    if let Some(f) = on_action.take() {
                        f(if action == DEFAULT_ACTION { None } else { Some(action.to_string()) });
                    }
                });
            }
            Err(e) => log::warn!("failed to show the notification: {e}"),
        })
        .is_ok()
}
