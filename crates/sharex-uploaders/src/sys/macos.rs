//! macOS Keychain via `/usr/bin/security`.

use super::OsSecretError;
use std::io::Write as _;
use std::process::{Command, Stdio};

/// `errSecInteractionNotAllowed` (locked/headless Keychain).
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = 36;
/// `errSecItemNotFound`.
const ERR_SEC_ITEM_NOT_FOUND: i32 = 44;
/// The most bytes of a secret one item gets. `security -i` reads lines of 4096 bytes and splits a longer one, and the
/// secret is sent as hex beside the names, so a longer secret (OneDrive's tokens are) is kept in parts.
const PART_MAX: usize = 1800;
/// A `security -i` line, with its newline, must be shorter than this: a longer one is split, and what was read of it
/// would save a cut-off secret over the old one.
const SECURITY_LINE_LIMIT: usize = 4096;
/// The value of an item whose secret is in parts: this, the parts' tag, `$` and their number.
const PARTS_PREFIX: &str = "$ShareXKeychainParts$";

fn quote_security_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' | '\r' => {}
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The secret in what `security find-generic-password -g` writes to stderr: `password: "text"` (as it is, quotes in it
/// not escaped), `password: 0x6361C3A9  "ca\303\251"` when a byte is not printable ASCII or is a backslash, and
/// `password: ` when empty. `-w` is not used: it prints those secrets as bare hex, which a secret can also be.
fn parse_password_line(stderr: &[u8]) -> Option<Vec<u8>> {
    let line = stderr.split(|&b| b == b'\n').find_map(|l| l.strip_prefix(b"password:"))?;
    let value = line.strip_prefix(b" ").unwrap_or(line);
    if value.is_empty() {
        return Some(Vec::new());
    }
    if let Some(hex) = value.strip_prefix(b"0x") {
        let hex = hex.split(|&b| b == b' ').next()?;
        let digit = |b: u8| (b as char).to_digit(16);
        return hex.chunks(2).map(|c| Some((digit(c[0])? * 16 + digit(*c.get(1)?)?) as u8)).collect();
    }
    value.strip_prefix(b"\"")?.strip_suffix(b"\"").map(<[u8]>::to_vec)
}

fn is_interaction_not_allowed(code: Option<i32>, stderr: &str) -> bool {
    code == Some(ERR_SEC_INTERACTION_NOT_ALLOWED)
        || stderr.to_ascii_lowercase().contains("user interaction is not allowed")
}

/// Keychain items, one value each.
trait Items {
    fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, OsSecretError>;
    fn set(&mut self, account: &str, value: &[u8]) -> Result<(), OsSecretError>;
    fn delete(&mut self, account: &str) -> Result<(), OsSecretError>;
}

/// The accounts of the parts a [`PARTS_PREFIX`] value names; none for any other value.
fn part_accounts(account: &str, value: &[u8]) -> Vec<String> {
    let named = || {
        let (tag, count) = std::str::from_utf8(value).ok()?.strip_prefix(PARTS_PREFIX)?.split_once('$')?;
        if tag.len() != 8 || !tag.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let count: usize = count.parse().ok().filter(|n| (1..=64).contains(n))?;
        Some((0..count).map(|i| format!("{account}#{tag}#{i}")).collect())
    };
    named().unwrap_or_default()
}

fn get_secret(items: &mut impl Items, account: &str) -> Result<Option<String>, OsSecretError> {
    let Some(mut value) = items.get(account)? else { return Ok(None) };
    let parts = part_accounts(account, &value);
    if !parts.is_empty() {
        value.clear();
        for part in parts {
            let bytes = items.get(&part)?.ok_or_else(|| OsSecretError::Backend("a part of the secret is missing".into()))?;
            value.extend_from_slice(&bytes);
        }
    }
    String::from_utf8(value).map(Some).map_err(|e| OsSecretError::Backend(format!("keychain secret is not UTF-8: {}", e.utf8_error())))
}

/// Saves `secret`, in parts when it is longer than [`PART_MAX`]. The parts have new names each time and the item that
/// names them is written after them, so a failure leaves the old secret readable.
fn set_secret(items: &mut impl Items, account: &str, secret: &[u8], tag: &str) -> Result<(), OsSecretError> {
    let old = items.get(account)?.map(|v| part_accounts(account, &v)).unwrap_or_default();
    if secret.len() <= PART_MAX {
        items.set(account, secret)?;
    } else {
        let marker = format!("{PARTS_PREFIX}{tag}${}", secret.len().div_ceil(PART_MAX));
        let new = part_accounts(account, marker.as_bytes());
        if new.is_empty() {
            return Err(OsSecretError::Backend("the secret is too long for the keychain".into()));
        }
        let written = new
            .iter()
            .zip(secret.chunks(PART_MAX))
            .try_for_each(|(part, bytes)| items.set(part, bytes))
            .and_then(|()| items.set(account, marker.as_bytes()));
        if let Err(e) = written {
            for part in &new {
                let _ = items.delete(part);
            }
            return Err(e);
        }
    }
    // A part left behind is only an unused entry.
    for part in old {
        let _ = items.delete(&part);
    }
    Ok(())
}

fn delete_secret(items: &mut impl Items, account: &str) -> Result<(), OsSecretError> {
    let parts = items.get(account)?.map(|v| part_accounts(account, &v)).unwrap_or_default();
    items.delete(account)?;
    parts.iter().try_for_each(|part| items.delete(part))
}

/// The items of one service in the default keychain, through `/usr/bin/security`: an item it creates trusts it, so
/// reading one back raises no Keychain prompt, whatever build of ShareX asks.
struct Tool<'a> {
    service: &'a str,
}

impl Items for Tool<'_> {
    fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, OsSecretError> {
        tool_get(self.service, account)
    }
    fn set(&mut self, account: &str, value: &[u8]) -> Result<(), OsSecretError> {
        tool_set(self.service, account, value)
    }
    fn delete(&mut self, account: &str) -> Result<(), OsSecretError> {
        tool_delete(self.service, account)
    }
}

pub fn secret_get(service: &str, account: &str) -> Result<Option<String>, OsSecretError> {
    get_secret(&mut Tool { service }, account)
}

pub fn secret_set(service: &str, account: &str, secret: &str) -> Result<(), OsSecretError> {
    let mut tag = [0u8; 4];
    super::os_random(&mut tag).map_err(|e| OsSecretError::Backend(format!("no random bytes: {e}")))?;
    let tag: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    set_secret(&mut Tool { service }, account, secret.as_bytes(), &tag)
}

pub fn secret_delete(service: &str, account: &str) -> Result<(), OsSecretError> {
    delete_secret(&mut Tool { service }, account)
}

fn tool_get(service: &str, account: &str) -> Result<Option<Vec<u8>>, OsSecretError> {
    let out = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-a", account, "-g"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| OsSecretError::Unavailable(format!("cannot run /usr/bin/security: {e}")))?;
    if out.status.success() {
        // The attributes go to stdout and the password to stderr.
        return parse_password_line(&out.stderr)
            .map(Some)
            .ok_or_else(|| OsSecretError::Backend("security printed no password".into()));
    }
    let code = out.status.code();
    if code == Some(ERR_SEC_ITEM_NOT_FOUND) {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if is_interaction_not_allowed(code, &stderr) {
        return Err(OsSecretError::Unavailable(format!("keychain interaction not allowed: {stderr}")));
    }
    Err(OsSecretError::Backend(format!("security find-generic-password failed: {stderr}")))
}

/// The `security -i` line that saves `secret`, or `Unavailable` when the tool could not read it whole (a long service
/// or account name; a long secret is already in parts).
fn add_password_line(service: &str, account: &str, secret: &[u8]) -> Result<String, OsSecretError> {
    let hex_secret: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    let line = format!(
        "add-generic-password -U -s {} -a {} -X {hex_secret}\n",
        quote_security_arg(service),
        quote_security_arg(account)
    );
    if line.len() >= SECURITY_LINE_LIMIT {
        return Err(OsSecretError::Unavailable("the keychain entry is too long for /usr/bin/security".into()));
    }
    Ok(line)
}

fn tool_set(service: &str, account: &str, secret: &[u8]) -> Result<(), OsSecretError> {
    // Use interactive mode (`security -i`) so the secret is sent over stdin and never appears in argv.
    let cmd = add_password_line(service, account, secret)?;
    let mut child = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OsSecretError::Unavailable(format!("cannot run /usr/bin/security: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cmd.as_bytes())
            .map_err(|e| OsSecretError::Backend(format!("writing to /usr/bin/security failed: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| OsSecretError::Backend(format!("waiting for /usr/bin/security failed: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    // What the tool wrote is never repeated: it can quote the line it read, which holds the secret.
    let code = out.status.code();
    if is_interaction_not_allowed(code, &String::from_utf8_lossy(&out.stderr)) {
        return Err(OsSecretError::Unavailable("keychain interaction not allowed".into()));
    }
    Err(OsSecretError::Backend(format!("security add-generic-password failed (exit code {code:?})")))
}

fn tool_delete(service: &str, account: &str) -> Result<(), OsSecretError> {
    let out = Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", service, "-a", account])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| OsSecretError::Unavailable(format!("cannot run /usr/bin/security: {e}")))?;
    let code = out.status.code();
    if out.status.success() || code == Some(ERR_SEC_ITEM_NOT_FOUND) {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if is_interaction_not_allowed(code, &stderr) {
        return Err(OsSecretError::Unavailable(format!("keychain interaction not allowed: {stderr}")));
    }
    Err(OsSecretError::Backend(format!("security delete-generic-password failed: {stderr}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_line_of_security_is_read() {
        // As macOS 27 printed them for items saved with these bytes.
        for (printed, secret) in [
            (&br#"password: "plain""#[..], &b"plain"[..]),
            (br#"password: "q"uote""#, br#"q"uote"#),
            (br#"password: 0x6261636B5C736C617368  "back\134slash""#, br"back\slash"),
            (br#"password: " lead trail ""#, b" lead trail "),
            (br#"password: 0x6361C3A9  "ca\303\251""#, "ca\u{e9}".as_bytes()),
            (br#"password: 0x610A62  "a\012b""#, b"a\nb"),
            (br#"password: "0x41""#, b"0x41"),
            (br#"password: "616263""#, b"616263"),
            (br#"password: "a"  "b""#, br#"a"  "b"#),
            (b"password: ", b""),
        ] {
            let mut printed = printed.to_vec();
            printed.push(b'\n');
            assert_eq!(parse_password_line(&printed).as_deref(), Some(secret), "{}", String::from_utf8_lossy(&printed));
        }
        assert_eq!(parse_password_line(b"keychain: x\n"), None);
    }

    #[derive(Default)]
    struct Fake {
        items: std::collections::BTreeMap<String, Vec<u8>>,
        fail_set_of: Option<&'static str>,
    }

    impl Items for Fake {
        fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, OsSecretError> {
            Ok(self.items.get(account).cloned())
        }
        fn set(&mut self, account: &str, value: &[u8]) -> Result<(), OsSecretError> {
            assert!(value.len() <= PART_MAX);
            if self.fail_set_of.is_some_and(|end| account.ends_with(end)) {
                return Err(OsSecretError::Backend("full".into()));
            }
            self.items.insert(account.into(), value.to_vec());
            Ok(())
        }
        fn delete(&mut self, account: &str) -> Result<(), OsSecretError> {
            self.items.remove(account);
            Ok(())
        }
    }

    #[test]
    fn a_long_secret_is_kept_in_parts_that_are_replaced_and_deleted_with_it() {
        let mut keychain = Fake::default();
        // Two-byte characters, one of which is split between two parts.
        let long = format!("a{}", "\u{e9}".repeat(PART_MAX));
        set_secret(&mut keychain, "k", long.as_bytes(), "00000001").unwrap();
        assert_eq!(keychain.items.len(), 4, "the item and three parts");
        assert_eq!(get_secret(&mut keychain, "k").unwrap().as_deref(), Some(long.as_str()));

        // A failed save leaves the old secret and no new parts.
        keychain.fail_set_of = Some("#00000002#1");
        assert!(set_secret(&mut keychain, "k", &[b'b'; PART_MAX + 1], "00000002").is_err());
        assert_eq!(keychain.items.len(), 4);
        assert_eq!(get_secret(&mut keychain, "k").unwrap().as_deref(), Some(long.as_str()));

        keychain.fail_set_of = None;
        set_secret(&mut keychain, "k", &[b'c'; PART_MAX + 1], "00000003").unwrap();
        assert_eq!(keychain.items.len(), 3, "the old parts are gone");
        set_secret(&mut keychain, "k", b"short", "00000004").unwrap();
        assert_eq!(keychain.items.len(), 1);
        set_secret(&mut keychain, "k", long.as_bytes(), "00000005").unwrap();
        delete_secret(&mut keychain, "k").unwrap();
        assert!(keychain.items.is_empty());
    }

    #[test]
    fn a_line_the_tool_would_split_is_refused() {
        let line = |account: usize| add_password_line("ShareX", &"a".repeat(account), b"secret");
        let overhead = line(0).unwrap().len();
        assert_eq!(line(SECURITY_LINE_LIMIT - 1 - overhead).unwrap().len(), SECURITY_LINE_LIMIT - 1);
        assert!(matches!(line(SECURITY_LINE_LIMIT - overhead), Err(OsSecretError::Unavailable(_))));
        // A full part under an account as long as ShareX's fits.
        let account = format!("UploadersConfig:{}#00000000#63", "0".repeat(32));
        assert!(add_password_line("ShareX", &account, &[b'a'; PART_MAX]).is_ok());
    }

    #[test]
    fn only_a_marker_shaped_as_ours_names_parts() {
        assert_eq!(part_accounts("k", b"$ShareXKeychainParts$0a1b2c3d$2"), ["k#0a1b2c3d#0", "k#0a1b2c3d#1"]);
        for other in ["0A1B2C3D$2", "0a1b2c3$2", "0a1b2c3d4$2", "0a1b2c3g$2", "$2", "0a1b2c3d$0", "0a1b2c3d$65"] {
            assert!(part_accounts("k", format!("{PARTS_PREFIX}{other}").as_bytes()).is_empty(), "{other}");
        }
    }

    #[test]
    fn the_keychain_refusing_interaction_is_recognised() {
        assert!(is_interaction_not_allowed(Some(36), ""));
        assert!(is_interaction_not_allowed(Some(1), "User interaction is not allowed."));
        assert!(!is_interaction_not_allowed(Some(51), "other error"));
    }
}
