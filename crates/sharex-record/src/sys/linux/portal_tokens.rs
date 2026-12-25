//! Per-monitor storage and decision logic for `xdg-desktop-portal` ScreenCast restore tokens.
//!
//! Tokens are single-use secrets issued by the compositor/portal. They are stored in ShareX's
//! per-user Linux data directory (`$XDG_DATA_HOME/sharex/portal-screencast-tokens.json`, falling
//! back to `$HOME/.local/share/sharex/portal-screencast-tokens.json`) with mode `0600`, written
//! atomically without following symlinks, and never logged or printed in `Debug` output.

use crate::PixelRect;
use ashpd::desktop::PersistMode;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Minimum `org.freedesktop.portal.ScreenCast` interface version supporting `persist_mode`
/// and `restore_token`.
pub const SCREENCAST_PERSIST_MIN_VERSION: u32 = 4;

const STORE_FILE_NAME: &str = "portal-screencast-tokens.json";
const STORE_SCHEMA_VERSION: u64 = 1;
const MAX_STORE_BYTES: u64 = 64 * 1024;
const MAX_TOKENS: usize = 64;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Hardware and connector attributes reported for a Wayland output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorIdentity {
    pub connector: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub description: Option<String>,
}

/// A Wayland monitor with a stable identity key and both logical and physical geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetMonitor {
    pub key: String,
    pub logical_x: i32,
    pub logical_y: i32,
    pub logical_w: i32,
    pub logical_h: i32,
    pub mode_w: u32,
    pub mode_h: u32,
    pub physical: PixelRect,
    pub connector: Option<String>,
    /// The connectors of the other outputs, by [`tell_apart`].
    pub other_connectors: Vec<String>,
    /// Whether a stream's size alone tells this output from the others, by [`tell_apart`].
    pub size_is_unique: bool,
}

impl TargetMonitor {
    /// The sizes a portal may give for this output: logical, its own upright mode, or its part of the pixel grid.
    fn sizes(&self) -> impl Iterator<Item = (u32, u32)> {
        let logical = (self.logical_w.max(0) as u32, self.logical_h.max(0) as u32);
        [logical, (self.mode_w, self.mode_h), (self.physical.width, self.physical.height)]
            .into_iter()
            .filter(|&(w, h)| w > 0 && h > 0)
    }
}

/// Notes on each output what tells it from the others. `outputs` is how many there are, the ones left out too.
pub fn tell_apart(monitors: &mut [TargetMonitor], outputs: usize) {
    for i in 0..monitors.len() {
        let others = || monitors.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, m)| m);
        let connectors = others().filter_map(|m| m.connector.clone()).collect();
        let unique = monitors.len() == outputs && !monitors[i].sizes().any(|size| others().any(|m| m.sizes().any(|s| s == size)));
        monitors[i].other_connectors = connectors;
        monitors[i].size_is_unique = unique;
    }
}

/// Builds a stable token-map key for a Wayland output, or `None` if no stable identifier exists.
pub fn monitor_key(id: &MonitorIdentity) -> Option<String> {
    let clean = |s: Option<&str>| -> Option<String> {
        let trimmed = s?.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.chars().filter(|c| !c.is_control()).collect())
    };
    let connector = clean(id.connector.as_deref());
    let make = clean(id.make.as_deref());
    let model = clean(id.model.as_deref());
    let description = clean(id.description.as_deref());

    let mut parts = Vec::new();
    if let Some(c) = connector {
        parts.push(format!("connector:{c}"));
        if let Some(mk) = make {
            parts.push(format!("make:{mk}"));
        }
        if let Some(md) = model {
            parts.push(format!("model:{md}"));
        }
    } else if make.is_some() || model.is_some() {
        if let Some(mk) = make {
            parts.push(format!("make:{mk}"));
        }
        if let Some(md) = model {
            parts.push(format!("model:{md}"));
        }
        if let Some(d) = description {
            parts.push(format!("desc:{d}"));
        }
    } else {
        let d = description?;
        parts.push(format!("desc:{d}"));
    }

    Some(parts.join("|"))
}

/// Selects the single monitor whose physical rectangle fully contains `region`.
/// Returns `None` if the region is empty, spans multiple monitors, or matches ambiguously.
pub fn select_target_monitor(region: PixelRect, monitors: &[TargetMonitor]) -> Option<&TargetMonitor> {
    if region.is_empty() {
        return None;
    }
    let mut matched: Option<&TargetMonitor> = None;
    for monitor in monitors {
        let p = monitor.physical;
        let contains = !p.is_empty()
            && region.x >= p.x
            && region.y >= p.y
            && region.right() <= p.right()
            && region.bottom() <= p.bottom();
        if contains {
            if matched.is_some() {
                return None;
            }
            matched = Some(monitor);
        }
    }
    matched
}

/// Checks whether a portal stream shows the requested monitor. When that is not certain, it does not match.
///
/// Portals differ in what they tell. wlroots, Hyprland's since May 2026 and KDE's current one give the output's name as
/// the mapping id. GNOME gives the position and an id of its own. Plasma 5.27 and 6.0 give only the size, and Hyprland's
/// older one says (0, 0) for every output.
///
/// `position` is in logical compositor coordinates; for the forms of `size`, see [`TargetMonitor::sizes`].
pub fn stream_matches_monitor(
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    mapping_id: Option<&str>,
    target: &TargetMonitor,
) -> bool {
    if let Some(id) = mapping_id {
        if target.connector.as_deref() == Some(id) {
            return true;
        }
        if target.other_connectors.iter().any(|c| c == id) {
            return false;
        }
    }
    let Some((w, h)) = size else {
        return false;
    };
    if w <= 0 || h <= 0 || !target.sizes().any(|s| s == (w as u32, h as u32)) {
        return false;
    }
    match position {
        // Said by a portal that gives an id of its own, it is a real position.
        Some((0, 0)) if mapping_id.is_none() => target.size_is_unique,
        Some(position) => position == (target.logical_x, target.logical_y),
        None => target.size_is_unique,
    }
}

/// Persistence settings passed to `SelectSources`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistencePlan {
    pub persist_mode: PersistMode,
    pub restore_token: Option<String>,
}

impl PersistencePlan {
    pub fn should_persist(&self) -> bool {
        self.persist_mode != PersistMode::DoNot
    }

    pub fn used_token(&self) -> bool {
        self.restore_token.is_some()
    }
}

/// Decides `persist_mode` and whether to pass a saved restore token for one portal attempt.
pub fn plan_attempt(
    portal_version: u32,
    is_window: bool,
    target_key: Option<&str>,
    saved_token: Option<&str>,
    allow_token: bool,
) -> PersistencePlan {
    if portal_version < SCREENCAST_PERSIST_MIN_VERSION || is_window || target_key.is_none() {
        return PersistencePlan {
            persist_mode: PersistMode::DoNot,
            restore_token: None,
        };
    }
    let restore_token = if allow_token {
        saved_token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
    } else {
        None
    };
    PersistencePlan {
        persist_mode: PersistMode::ExplicitlyRevoked,
        restore_token,
    }
}

/// Action to take after a portal error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorAction {
    /// Drop the saved token and retry once with a normal interactive prompt.
    DropTokenAndRetry,
    /// Return the error to the caller without retrying.
    Propagate,
}

/// Decides whether a portal failure should clear a stale token and re-prompt once.
/// User cancellations always propagate immediately without a second prompt.
pub fn decide_after_error(used_token: bool, is_cancel: bool) -> ErrorAction {
    if is_cancel {
        ErrorAction::Propagate
    } else if used_token {
        ErrorAction::DropTokenAndRetry
    } else {
        ErrorAction::Propagate
    }
}

/// How to update the token store after a stream starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenUpdate {
    Save(String),
    Remove,
    Leave,
}

/// Action to take after the portal returns a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartDecision {
    Accept { token_update: TokenUpdate },
    DropTokenAndRetry,
}

/// Validates a started stream against persistence rules and decides what to store.
pub fn decide_after_start(
    persist: bool,
    used_token: bool,
    matches_target: bool,
    new_token: Option<&str>,
) -> StartDecision {
    if !persist {
        return StartDecision::Accept {
            token_update: TokenUpdate::Leave,
        };
    }
    if used_token && !matches_target {
        return StartDecision::DropTokenAndRetry;
    }
    if matches_target {
        let token_update = match new_token.map(str::trim).filter(|t| !t.is_empty()) {
            Some(tok) => TokenUpdate::Save(tok.to_string()),
            // Tokens are single-use: if the portal omitted a replacement, discard the spent one.
            None if used_token => TokenUpdate::Remove,
            None => TokenUpdate::Leave,
        };
        return StartDecision::Accept { token_update };
    }
    // Fresh prompt where the user picked a different monitor: keep the chosen stream without
    // poisoning the requested monitor's saved slot.
    StartDecision::Accept {
        token_update: TokenUpdate::Leave,
    }
}

/// Returns ShareX's per-user Linux path for portal restore tokens.
pub fn default_token_store_path() -> Option<PathBuf> {
    token_store_path_from_env(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"))
}

fn token_store_path_from_env(
    xdg_data_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let base = absolute_env_dir(xdg_data_home.as_deref()).or_else(|| {
        absolute_env_dir(home.as_deref()).map(|h| h.join(".local").join("share"))
    })?;
    Some(base.join("sharex").join(STORE_FILE_NAME))
}

fn absolute_env_dir(value: Option<&OsStr>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    if !path.as_os_str().is_empty() && path.is_absolute() {
        Some(path)
    } else {
        None
    }
}

/// Per-monitor restore token map. `Debug` intentionally omits token values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TokenStore {
    tokens: BTreeMap<String, String>,
}

impl fmt::Debug for TokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenStore")
            .field("keys", &self.tokens.keys().collect::<Vec<_>>())
            .field("token_count", &self.tokens.len())
            .finish()
    }
}

impl TokenStore {
    /// Loads tokens from `path`, returning an empty store if missing, non-regular, oversized,
    /// unreadable, or corrupt.
    pub fn load(path: &Path) -> Self {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Self::default();
        };
        if !meta.file_type().is_file() || meta.len() > MAX_STORE_BYTES {
            log::warn!("Ignoring ScreenCast restore token store with unexpected file type or size");
            return Self::default();
        }
        let Ok(file) = fs::File::open(path) else {
            return Self::default();
        };
        let mut content = String::new();
        if file.take(MAX_STORE_BYTES + 1).read_to_string(&mut content).is_err()
            || content.len() as u64 > MAX_STORE_BYTES
        {
            log::warn!("Ignoring unreadable or oversized ScreenCast restore token store");
            return Self::default();
        }
        match parse_store_json(&content) {
            Ok(store) => store,
            Err(()) => {
                log::warn!("Ignoring corrupt ScreenCast restore token store");
                Self::default()
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.tokens.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: String, token: String) {
        let key = key.trim();
        let token = token.trim();
        if key.is_empty() || token.is_empty() {
            return;
        }
        // A store above the limit would not load again, so the new token takes another's place.
        if self.tokens.len() >= MAX_TOKENS && !self.tokens.contains_key(key) {
            self.tokens.pop_first();
        }
        self.tokens.insert(key.to_string(), token.to_string());
    }

    pub fn remove(&mut self, key: &str) -> bool {
        self.tokens.remove(key).is_some()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Writes the store atomically with mode `0600` without following symlinks.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "token store path has no parent directory",
            ));
        };

        if let Ok(meta) = fs::symlink_metadata(path)
            && !meta.file_type().is_file()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to replace non-regular token store path",
            ));
        }

        if self.tokens.is_empty() && !path.exists() {
            return Ok(());
        }

        if !parent.exists() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }

        let payload = format_store_json(self);
        let nonce = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{STORE_FILE_NAME}.{}.{nonce}.tmp", std::process::id());
        let tmp_path = parent.join(tmp_name);

        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)?;
            // Enforce 0600 explicitly regardless of process umask.
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(payload.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_result
    }
}

fn format_store_json(store: &TokenStore) -> String {
    let mut out = String::new();
    out.push_str("{\n  \"version\": 1,\n  \"tokens\": {");
    let mut iter = store.tokens.iter();
    if let Some((first_k, first_v)) = iter.next() {
        out.push('\n');
        push_kv(&mut out, first_k, first_v);
        for (k, v) in iter {
            out.push_str(",\n");
            push_kv(&mut out, k, v);
        }
        out.push_str("\n  ");
    }
    out.push_str("}\n}\n");
    out
}

fn push_kv(out: &mut String, key: &str, value: &str) {
    out.push_str("    ");
    push_json_string(out, key);
    out.push_str(": ");
    push_json_string(out, value);
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Strict parser for `{"version": 1, "tokens": {"<key>": "<token>", ...}}`.
fn parse_store_json(input: &str) -> Result<TokenStore, ()> {
    let mut parser = JsonCursor::new(input);
    parser.expect_byte(b'{')?;
    let mut version: Option<u64> = None;
    let mut tokens: Option<BTreeMap<String, String>> = None;

    parser.skip_ws();
    if parser.consume_byte(b'}') {
        return Err(());
    }
    loop {
        let field = parser.parse_string()?;
        parser.expect_byte(b':')?;
        match field.as_str() {
            "version" => {
                if version.is_some() {
                    return Err(());
                }
                version = Some(parser.parse_u64()?);
            }
            "tokens" => {
                if tokens.is_some() {
                    return Err(());
                }
                tokens = Some(parser.parse_string_map()?);
            }
            _ => return Err(()),
        }
        parser.skip_ws();
        if parser.consume_byte(b',') {
            continue;
        }
        parser.expect_byte(b'}')?;
        break;
    }

    parser.skip_ws();
    if !parser.is_eof() {
        return Err(());
    }

    if version != Some(STORE_SCHEMA_VERSION) {
        return Err(());
    }
    let Some(map) = tokens else {
        return Err(());
    };
    Ok(TokenStore { tokens: map })
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn consume_byte(&mut self, expected: u8) -> bool {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), ()> {
        if self.consume_byte(expected) {
            Ok(())
        } else {
            Err(())
        }
    }

    fn parse_u64(&mut self) -> Result<u64, ()> {
        self.skip_ws();
        let start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(());
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| ())?;
        if s.len() > 1 && s.starts_with('0') {
            return Err(());
        }
        s.parse::<u64>().map_err(|_| ())
    }

    fn parse_string_map(&mut self) -> Result<BTreeMap<String, String>, ()> {
        self.expect_byte(b'{')?;
        let mut map = BTreeMap::new();
        parser_skip_ws(self);
        if self.consume_byte(b'}') {
            return Ok(map);
        }
        loop {
            if map.len() >= MAX_TOKENS {
                return Err(());
            }
            let key = self.parse_string()?;
            self.expect_byte(b':')?;
            let val = self.parse_string()?;
            if key.trim().is_empty() || val.trim().is_empty() || map.contains_key(&key) {
                return Err(());
            }
            map.insert(key, val);
            if self.consume_byte(b',') {
                continue;
            }
            self.expect_byte(b'}')?;
            break;
        }
        Ok(map)
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let start = self.pos;
            while let Some(&b) = self.bytes.get(self.pos) {
                if b == b'"' || b == b'\\' {
                    break;
                }
                if b < 0x20 {
                    return Err(());
                }
                self.pos += 1;
            }
            if self.pos > start {
                let chunk = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| ())?;
                out.push_str(chunk);
            }
            let Some(&b) = self.bytes.get(self.pos) else {
                return Err(());
            };
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            let Some(&esc) = self.bytes.get(self.pos) else {
                return Err(());
            };
            self.pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{08}'),
                b'f' => out.push('\u{0C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let code = self.parse_hex4()?;
                    let ch = if (0xD800..=0xDBFF).contains(&code) {
                        if self.bytes.get(self.pos) != Some(&b'\\')
                            || self.bytes.get(self.pos + 1) != Some(&b'u')
                        {
                            return Err(());
                        }
                        self.pos += 2;
                        let low = self.parse_hex4()?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err(());
                        }
                        let scalar = 0x10000
                            + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                        char::from_u32(scalar).ok_or(())?
                    } else if (0xDC00..=0xDFFF).contains(&code) {
                        return Err(());
                    } else {
                        char::from_u32(code as u32).ok_or(())?
                    };
                    out.push(ch);
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        let end = self.pos.checked_add(4).ok_or(())?;
        let slice = self.bytes.get(self.pos..end).ok_or(())?;
        let s = std::str::from_utf8(slice).map_err(|_| ())?;
        self.pos = end;
        u16::from_str_radix(s, 16).map_err(|_| ())
    }
}

fn parser_skip_ws(cursor: &mut JsonCursor<'_>) {
    cursor.skip_ws();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn sample_monitor(
        key: &str,
        logical: (i32, i32, i32, i32),
        mode: (u32, u32),
        physical: PixelRect,
    ) -> TargetMonitor {
        TargetMonitor {
            key: key.into(),
            logical_x: logical.0,
            logical_y: logical.1,
            logical_w: logical.2,
            logical_h: logical.3,
            mode_w: mode.0,
            mode_h: mode.1,
            physical,
            connector: Some(key.into()),
            other_connectors: Vec::new(),
            size_is_unique: true,
        }
    }

    #[test]
    fn monitor_key_prefers_connector_with_make_and_model() {
        let id = MonitorIdentity {
            connector: Some(" DP-1 ".into()),
            make: Some("Dell Inc.".into()),
            model: Some("U2723QE".into()),
            description: Some("Dell 27".into()),
        };
        assert_eq!(monitor_key(&id).as_deref(), Some("connector:DP-1|make:Dell Inc.|model:U2723QE"));

        let conn_only = MonitorIdentity {
            connector: Some("eDP-1".into()),
            ..Default::default()
        };
        assert_eq!(monitor_key(&conn_only).as_deref(), Some("connector:eDP-1"));

        let make_model = MonitorIdentity {
            make: Some("LG".into()),
            model: Some("27GP850".into()),
            description: Some("Display 2".into()),
            ..Default::default()
        };
        assert_eq!(monitor_key(&make_model).as_deref(), Some("make:LG|model:27GP850|desc:Display 2"));

        let desc_only = MonitorIdentity {
            description: Some("Built-in".into()),
            ..Default::default()
        };
        assert_eq!(monitor_key(&desc_only).as_deref(), Some("desc:Built-in"));

        assert_eq!(monitor_key(&MonitorIdentity::default()), None);
    }

    #[test]
    fn select_target_monitor_requires_single_containing_output() {
        let left = sample_monitor("m1", (0, 0, 1920, 1080), (1920, 1080), PixelRect::new(0, 0, 1920, 1080));
        let right = sample_monitor("m2", (1920, 0, 2560, 1440), (2560, 1440), PixelRect::new(1920, 0, 2560, 1440));
        let monitors = [left, right];

        assert_eq!(
            select_target_monitor(PixelRect::new(100, 100, 640, 480), &monitors).map(|m| m.key.as_str()),
            Some("m1")
        );
        assert_eq!(
            select_target_monitor(PixelRect::new(2000, 50, 800, 600), &monitors).map(|m| m.key.as_str()),
            Some("m2")
        );
        // Spanning across two monitors is ambiguous -> no token persistence.
        assert_eq!(select_target_monitor(PixelRect::new(1800, 100, 400, 300), &monitors), None);
        assert_eq!(select_target_monitor(PixelRect::new(0, 0, 0, 100), &monitors), None);
    }

    #[test]
    fn stream_matches_monitor_accepts_logical_mode_or_physical_size() {
        let scaled = sample_monitor("DP-1", (1920, 0, 2048, 1152), (2560, 1440), PixelRect::new(2400, 0, 2560, 1440));

        assert!(stream_matches_monitor(Some((1920, 0)), Some((2048, 1152)), None, &scaled));
        assert!(stream_matches_monitor(Some((1920, 0)), Some((2560, 1440)), None, &scaled));
        // Wrong position.
        assert!(!stream_matches_monitor(Some((100, 0)), Some((2560, 1440)), None, &scaled));
        // Wrong size.
        assert!(!stream_matches_monitor(Some((1920, 0)), Some((1920, 1080)), None, &scaled));
        assert!(!stream_matches_monitor(Some((1920, 0)), None, None, &scaled));
    }

    #[test]
    fn a_stream_without_a_real_position_matches_only_by_name_or_a_size_of_its_own() {
        let full_hd = |key: &str, x: i32| sample_monitor(key, (x, 0, 1920, 1080), (1920, 1080), PixelRect::new(x, 0, 1920, 1080));
        let laptop = sample_monitor("eDP-1", (3840, 0, 1280, 800), (2560, 1600), PixelRect::new(3840, 0, 2560, 1600));
        let mut monitors = [full_hd("DP-1", 0), full_hd("DP-2", 1920), laptop];
        tell_apart(&mut monitors, 3);
        let [left, right, laptop] = &monitors;
        let size = Some((1920, 1080));

        // Plasma 5.27 and 6.0 give no position, Hyprland's older portal always (0, 0): the twins cannot be told apart.
        for position in [None, Some((0, 0))] {
            assert!(!stream_matches_monitor(position, size, None, left));
            assert!(!stream_matches_monitor(position, size, None, right));
            assert!(stream_matches_monitor(position, Some((2560, 1600)), None, laptop));
        }
        // The output's name decides, whatever the position.
        assert!(stream_matches_monitor(Some((0, 0)), size, Some("DP-2"), right));
        assert!(!stream_matches_monitor(Some((0, 0)), size, Some("DP-2"), left));
        // GNOME: a real position, with an id that is no output's name.
        assert!(stream_matches_monitor(Some((0, 0)), size, Some("8d3f"), left));
        assert!(!stream_matches_monitor(Some((0, 0)), size, Some("8d3f"), right));

        // A 4K screen at 200% has the logical size of a Full HD one.
        let hidpi = sample_monitor("DP-3", (1920, 0, 1920, 1080), (3840, 2160), PixelRect::new(3840, 0, 3840, 2160));
        let mut monitors = [full_hd("DP-1", 0), hidpi];
        tell_apart(&mut monitors, 2);
        assert!(!monitors[0].size_is_unique && !monitors[1].size_is_unique);
        // One output, and one that is there but could not be read.
        tell_apart(&mut monitors[..1], 1);
        assert!(monitors[0].size_is_unique);
        tell_apart(&mut monitors[..1], 2);
        assert!(!monitors[0].size_is_unique);
    }

    #[test]
    fn plan_attempt_respects_portal_version_window_and_retry() {
        assert_eq!(
            plan_attempt(3, false, Some("m1"), Some("tok"), true),
            PersistencePlan {
                persist_mode: PersistMode::DoNot,
                restore_token: None,
            }
        );
        assert_eq!(
            plan_attempt(4, true, Some("m1"), Some("tok"), true),
            PersistencePlan {
                persist_mode: PersistMode::DoNot,
                restore_token: None,
            }
        );
        assert_eq!(
            plan_attempt(4, false, None, Some("tok"), true),
            PersistencePlan {
                persist_mode: PersistMode::DoNot,
                restore_token: None,
            }
        );
        assert_eq!(
            plan_attempt(4, false, Some("m1"), Some("tok"), true),
            PersistencePlan {
                persist_mode: PersistMode::ExplicitlyRevoked,
                restore_token: Some("tok".into()),
            }
        );
        assert_eq!(
            plan_attempt(4, false, Some("m1"), Some("tok"), false),
            PersistencePlan {
                persist_mode: PersistMode::ExplicitlyRevoked,
                restore_token: None,
            }
        );
        assert_eq!(
            plan_attempt(5, false, Some("m1"), Some("   "), true),
            PersistencePlan {
                persist_mode: PersistMode::ExplicitlyRevoked,
                restore_token: None,
            }
        );
    }

    #[test]
    fn decide_after_error_never_retries_on_cancel() {
        assert_eq!(decide_after_error(true, true), ErrorAction::Propagate);
        assert_eq!(decide_after_error(false, true), ErrorAction::Propagate);
        assert_eq!(decide_after_error(true, false), ErrorAction::DropTokenAndRetry);
        assert_eq!(decide_after_error(false, false), ErrorAction::Propagate);
    }

    #[test]
    fn decide_after_start_handles_rotation_mismatch_and_single_use() {
        assert_eq!(
            decide_after_start(false, false, false, Some("new")),
            StartDecision::Accept {
                token_update: TokenUpdate::Leave,
            }
        );
        assert_eq!(
            decide_after_start(true, true, false, Some("new")),
            StartDecision::DropTokenAndRetry
        );
        assert_eq!(
            decide_after_start(true, true, true, Some("rotated")),
            StartDecision::Accept {
                token_update: TokenUpdate::Save("rotated".into()),
            }
        );
        // Single-use: missing replacement clears the spent token.
        assert_eq!(
            decide_after_start(true, true, true, None),
            StartDecision::Accept {
                token_update: TokenUpdate::Remove,
            }
        );
        // Fresh prompt matching target saves token.
        assert_eq!(
            decide_after_start(true, false, true, Some("fresh")),
            StartDecision::Accept {
                token_update: TokenUpdate::Save("fresh".into()),
            }
        );
        // Fresh prompt where user chose another monitor does not poison target key.
        assert_eq!(
            decide_after_start(true, false, false, Some("other")),
            StartDecision::Accept {
                token_update: TokenUpdate::Leave,
            }
        );
    }

    #[test]
    fn token_store_path_follows_xdg_data_home_then_home() {
        assert_eq!(
            token_store_path_from_env(Some("/custom/data".into()), Some("/home/u".into())),
            Some(PathBuf::from("/custom/data/sharex/portal-screencast-tokens.json"))
        );
        // Relative XDG_DATA_HOME is ignored per XDG spec.
        assert_eq!(
            token_store_path_from_env(Some("relative/path".into()), Some("/home/u".into())),
            Some(PathBuf::from("/home/u/.local/share/sharex/portal-screencast-tokens.json"))
        );
        assert_eq!(token_store_path_from_env(None, None), None);
    }

    #[test]
    fn token_store_roundtrip_permissions_and_redacted_debug() {
        let dir = sharex_test_support::temp_dir("portal-tokens");
        let path = dir.join("sharex").join(STORE_FILE_NAME);

        let mut store = TokenStore::default();
        store.set("connector:DP-1|make:Dell\"Inc\\1".into(), "secret-tok-\n\t-123".into());
        store.set("connector:HDMI-A-1".into(), "token-two".into());
        store.save(&path).expect("save succeeds");

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        let loaded = TokenStore::load(&path);
        assert_eq!(loaded.get("connector:DP-1|make:Dell\"Inc\\1"), Some("secret-tok-\n\t-123"));
        assert_eq!(loaded.get("connector:HDMI-A-1"), Some("token-two"));

        let dbg = format!("{loaded:?}");
        assert!(!dbg.contains("secret-tok"), "Debug leaked token: {dbg}");
        assert!(!dbg.contains("token-two"), "Debug leaked token: {dbg}");
    }

    #[test]
    fn a_full_token_store_makes_room_and_still_loads() {
        let path = sharex_test_support::temp_dir("portal-tokens-full").join(STORE_FILE_NAME);
        let mut store = TokenStore::default();
        for i in 0..=MAX_TOKENS {
            store.set(format!("connector:DP-{i:02}"), "token".into());
        }
        // One that is there already takes no other's place.
        store.set("connector:DP-01".into(), "newer".into());
        store.save(&path).unwrap();
        let loaded = TokenStore::load(&path);
        assert_eq!(loaded.tokens.len(), MAX_TOKENS);
        assert_eq!(loaded.get("connector:DP-00"), None);
        assert_eq!(loaded.get("connector:DP-01"), Some("newer"));
        assert_eq!(loaded.get("connector:DP-64"), Some("token"));
    }

    #[test]
    fn token_store_ignores_corrupt_wrong_version_and_symlinks() {
        let dir = sharex_test_support::temp_dir("portal-tokens-bad");
        for (name, body) in [
            ("garbage.json", "{not json"),
            ("wrong-ver.json", r#"{"version": 2, "tokens": {"a": "b"}}"#),
            ("extra-field.json", r#"{"version": 1, "tokens": {"a": "b"}, "extra": 1}"#),
            ("empty-tok.json", r#"{"version": 1, "tokens": {"a": ""}}"#),
            ("dup-key.json", r#"{"version": 1, "tokens": {"a": "1", "a": "2"}}"#),
            ("trailing.json", r#"{"version": 1, "tokens": {}} trailing"#),
        ] {
            let p = dir.join(name);
            fs::write(&p, body).unwrap();
            assert!(TokenStore::load(&p).is_empty(), "{name} should be ignored");
        }

        let target = dir.join("real.json");
        let link = dir.join("link.json");
        fs::write(&target, r#"{"version": 1, "tokens": {"a": "b"}}"#).unwrap();
        symlink(&target, &link).unwrap();
        assert!(TokenStore::load(&link).is_empty());

        let mut store = TokenStore::default();
        store.set("a".into(), "new".into());
        assert!(store.save(&link).is_err());
    }

    #[test]
    fn json_parser_handles_unicode_escapes_and_rejects_bad_surrogates() {
        let ok = parse_store_json(r#"{"version": 1, "tokens": {"DP-\u0031": "a\u002db\uD83D\uDE00"}}"#)
            .expect("valid unicode escapes");
        assert_eq!(ok.get("DP-1"), Some("a-b😀"));
        assert!(parse_store_json(r#"{"version": 1, "tokens": {"a": "\uD800"}}"#).is_err());
        assert!(parse_store_json(r#"{"version": 1, "tokens": {"a": "\uDC00"}}"#).is_err());
    }
}
