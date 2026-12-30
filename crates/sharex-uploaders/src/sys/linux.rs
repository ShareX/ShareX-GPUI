//! Secret Service via `secret-tool`.

use super::OsSecretError;
use std::io::Write as _;
use std::process::{Command, Stdio};

/// The most bytes `secret-tool store` reads: it saves the start of a longer secret and still exits with 0.
const SECRET_MAX: usize = 8192;

/// `secret-tool` with its messages in English, as [`is_unavailable_stderr`] reads them: GLib, which writes most of them,
/// translates them. Only the language, as another locale would change how it reads its arguments.
fn secret_tool() -> Command {
    let mut command = Command::new("secret-tool");
    command.env("LANGUAGE", "en");
    command
}

fn is_unavailable_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("serviceunknown")
        || lower.contains("namehasnoowner")
        || lower.contains("spawn.servicenotfound")
        || lower.contains("cannot autolaunch d-bus")
        || lower.contains("cannot spawn a message bus")
        || lower.contains("could not connect")
        || lower.contains("failed to connect")
        || lower.contains("not provided by any .service files")
}

/// Whether `secret-tool lookup` or `clear` found no such entry: it exits with 1 and says nothing, as it does say what
/// went wrong otherwise.
fn nothing_found(code: Option<i32>, stderr: &str) -> bool {
    code == Some(1) && stderr.is_empty()
}

pub fn secret_get(service: &str, account: &str) -> Result<Option<String>, OsSecretError> {
    let out = secret_tool()
        .args(["lookup", "service", service, "account", account])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| OsSecretError::Unavailable(format!("secret-tool not available: {e}")))?;
    if out.status.success() {
        let text = String::from_utf8(out.stdout)
            .map_err(|e| OsSecretError::Backend(format!("secret-tool output is not UTF-8: {e}")))?;
        return Ok(Some(text));
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if nothing_found(out.status.code(), &stderr) {
        return Ok(None);
    }
    if is_unavailable_stderr(&stderr) {
        return Err(OsSecretError::Unavailable(stderr));
    }
    Err(OsSecretError::Backend(format!("secret-tool lookup failed: {stderr}")))
}

pub fn secret_set(service: &str, account: &str, secret: &str) -> Result<(), OsSecretError> {
    if secret.len() > SECRET_MAX {
        return Err(OsSecretError::Unavailable(format!("the secret is too long for secret-tool ({} > {SECRET_MAX} bytes)", secret.len())));
    }
    let label = format!("{service} ({account})");
    let mut child = secret_tool()
        .args(["store", "--label", &label, "service", service, "account", account])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OsSecretError::Unavailable(format!("secret-tool not available: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(secret.as_bytes())
            .map_err(|e| OsSecretError::Backend(format!("writing secret to secret-tool failed: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| OsSecretError::Backend(format!("waiting for secret-tool failed: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if is_unavailable_stderr(&stderr) {
        return Err(OsSecretError::Unavailable(stderr));
    }
    Err(OsSecretError::Backend(format!("secret-tool store failed: {stderr}")))
}

pub fn secret_delete(service: &str, account: &str) -> Result<(), OsSecretError> {
    let out = secret_tool()
        .args(["clear", "service", service, "account", account])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| OsSecretError::Unavailable(format!("secret-tool not available: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if nothing_found(out.status.code(), &stderr) {
        return Ok(());
    }
    if is_unavailable_stderr(&stderr) {
        return Err(OsSecretError::Unavailable(stderr));
    }
    Err(OsSecretError::Backend(format!("secret-tool clear failed: {stderr}")))
}

#[cfg(test)]
mod tests {
    use super::{OsSecretError, SECRET_MAX, is_unavailable_stderr, nothing_found, secret_set};

    #[test]
    fn a_secret_the_tool_would_cut_off_is_refused() {
        // Refused before the tool is started, so nothing reaches the user's keyring.
        assert!(matches!(secret_set("ShareX test", "long", &"a".repeat(SECRET_MAX + 1)), Err(OsSecretError::Unavailable(_))));
    }

    #[test]
    fn an_entry_that_is_not_there_is_not_an_error() {
        assert!(nothing_found(Some(1), ""));
        assert!(!nothing_found(Some(1), "secret-tool: Cannot autolaunch D-Bus without X11 $DISPLAY"));
        assert!(!nothing_found(Some(2), ""));
        assert!(!nothing_found(None, ""));
    }

    #[test]
    fn unavailable_stderr_matches_only_missing_daemon_or_bus_errors() {
        for missing in [
            "GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name org.freedesktop.secrets was not provided by any .service files",
            "GDBus.Error:org.freedesktop.DBus.Error.NameHasNoOwner: Could not activate remote peer.",
            "GDBus.Error:org.freedesktop.DBus.Error.Spawn.ServiceNotFound: The name org.freedesktop.secrets was not provided by any .service files",
            "Cannot autolaunch D-Bus without X11 $DISPLAY",
            "Failed to connect to bus: No such file or directory",
            // GLib's own, when nothing listens at the session bus's address.
            "secret-tool: Could not connect: No such file or directory",
            "secret-tool: Cannot spawn a message bus without a machine-id: Unable to load /var/lib/dbus/machine-id or /etc/machine-id",
        ] {
            assert!(is_unavailable_stderr(missing), "expected Unavailable for {missing}");
        }

        for backend in [
            "GDBus.Error:org.freedesktop.DBus.Error.AccessDenied: An AppArmor policy prevents this sender from sending this message",
            "GDBus.Error:org.freedesktop.Secret.Error.IsLocked: Cannot create an item in a locked collection",
            "secret-tool: org.freedesktop.secrets keyring is locked",
        ] {
            assert!(!is_unavailable_stderr(backend), "expected Backend error for {backend}");
        }
    }
}
