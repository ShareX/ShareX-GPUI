//! Byte-level round trip of the legacy config fixtures (R008 criterion 10 / SC-01): the exact
//! bytes the port's save writers produce, against the fixture files. `config_roundtrip` compares
//! parsed values; these tests pin the bytes, so churn a C# ShareX folder would see (key order,
//! formatting, trailing newline, BOM) shows up here.
//!
//! The version each fixture carries: `ApplicationConfig.json`, `HotkeysConfig.json` and
//! `UploadersConfig.accounts.json` carry `ApplicationVersion` 18.0.1, `UploadersConfig.json`
//! carries 22.5.0 (the port's own `SHAREX_VERSION`, and the one fixture without a BOM), and
//! `Hosted.sxcu` has no `ApplicationVersion` field at all — its `Version` field says 18.0.0.
//!
//! Each fixture is saved through the writer that produces its file, called directly:
//! `settings::save_private` for `ApplicationConfig` and `HotkeysConfig`, `UploadersConfig::save` for the
//! uploaders files (it holds the legacy-file guard and rewrites `ApplicationVersion` itself, as C#
//! `SettingsBase.Save` stamps the saving app's version), and `CustomUploaderItem::to_json` for
//! the `.sxcu` file. For the first two that is one layer below the app's own save:
//! `AppState::save` (crates/sharex-app/src/state.rs) calls `settings::save_private` only after stamping
//! `ApplicationVersion` to 22.5.0 on both configs and running `task_settings.cleanup()` on every
//! hotkey — the app stamps the version on save as C# `SettingsBase.Save` does
//! (legacy/ShareX.HelpersLib/Settings/SettingsBase.cs, line 88). So what these tests pin is the
//! writer's output, not the bytes a full app save would leave in the folder.
//!
//! One normalisation is applied, and only where the fixture differs from the writer in that exact
//! way: a UTF-8 BOM is stripped (`ApplicationConfig.json`, `HotkeysConfig.json`,
//! `UploadersConfig.accounts.json` and `Hosted.sxcu` carry one; the Rust save paths write plain
//! UTF-8). `UploadersConfig.json` has no BOM and is compared as-is. Every fixture is LF, like the
//! writer, so no CRLF conversion is needed and nothing else is normalised: key order, indentation,
//! number formatting, escaping, nulls and trailing newline are compared as written.
//!
//! Four of the five files are not yet byte-identical. Each of those tests pins the exact first
//! differing line (its number, the fixture text and the written text), and the three whose
//! difference is a key reorder (`ApplicationConfig.json`, `UploadersConfig.json`,
//! `UploadersConfig.accounts.json`) additionally assert that the reorder is line-preserving: with
//! one trailing comma stripped from each line (a key moved to or from an object's last, comma-less
//! position differs only by that comma), the sorted line lists of the fixture and the written bytes
//! are equal — the same lines, including repeats, in a different order. `Hosted.sxcu` has no
//! key-order difference, so its test pins the first difference only. `HotkeysConfig.json` is
//! byte-identical for `settings::save_private` alone — the app's save stamps the version and cleans up
//! the hotkeys first, so the file the app writes differs in at least the version line — and
//! asserts full equality. Together the two assertions mean a change to either side fails unless it
//! leaves the pinned first difference and the line multiset both intact (a further reorder below
//! the pinned line, for example, would still pass). Making a file byte-identical is an
//! improvement: when that happens, tighten its test to full equality.

use std::collections::BTreeMap;

use sharex_core::settings::{self, ApplicationConfig, HotkeysConfig};
use sharex_uploaders::custom::CustomUploaderItem;
use sharex_uploaders::UploadersConfig;

// The fixture texts are shared with the value-level round trip in
// crates/sharex-uploaders/tests/it/config_roundtrip.rs. `UploadersConfig.json` has no constant
// there, so this file includes it below.
use super::config_roundtrip::{APPLICATION_CONFIG, HOTKEYS_CONFIG, SXCU, UPLOADERS_ACCOUNTS};

/// The one fixture `config_roundtrip` holds no constant for (its test there reads the file
/// inline): BOM-less, and already carrying 22.5.0.
const UPLOADERS_CONFIG: &str = include_str!("../fixtures/UploadersConfig.json");

/// Stands in a first-difference report for the side that has no line there.
const END: &str = "<end of file>";

/// The fixture text as the Rust save paths write files: plain UTF-8. The BOM strip is the only
/// normalisation; see the module docs.
fn fixture_bytes(text: &str) -> Vec<u8> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .as_bytes()
        .to_vec()
}

/// Saves `value` through `settings::save_private`, the writer `AppState::save` calls for
/// `ApplicationConfig` and `HotkeysConfig`, and returns the bytes it wrote to disk. What
/// `AppState::save` does before that call — stamping `ApplicationVersion` to 22.5.0 on the config
/// and running `task_settings.cleanup()` on the hotkeys — is skipped here, so the bytes are the
/// writer's alone.
fn settings_save_bytes<T: serde::Serialize>(name: &str, value: &T) -> Vec<u8> {
    let path = std::env::temp_dir().join(format!(
        "sharex-uploaders-byte-{}-{name}",
        std::process::id()
    ));
    settings::save_private(value, &path, None).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    bytes
}

/// Saves `config` through `UploadersConfig::save`, the writer `AppState::save` calls for the
/// uploaders files, and returns the bytes it wrote to disk. The writer stamps `ApplicationVersion`
/// with the port's version itself (as C# `SettingsBase.Save` does), so the saved bytes carry
/// 22.5.0 whatever the fixture said.
fn uploaders_save_bytes(name: &str, config: &mut UploadersConfig) -> Vec<u8> {
    let path = std::env::temp_dir().join(format!(
        "sharex-uploaders-byte-{}-{name}",
        std::process::id()
    ));
    config.save(&path, None).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    // The values C# saves encrypted are encrypted again on Windows; the layout is what is compared here.
    crate::protected::decrypted(&String::from_utf8(bytes).unwrap()).into_bytes()
}

/// The first line on which the fixture and the saved bytes differ: its 1-based number, the fixture
/// line, and the saved line (`END` when that side has no line there). `None` when they are equal.
/// Splitting on `\n` keeps the empty string after a trailing newline as its own line, so a missing
/// or added final newline is reported instead of passing silently.
fn first_line_difference(expected: &str, actual: &str) -> Option<(usize, String, String)> {
    let expected_lines: Vec<&str> = expected.split('\n').collect();
    let actual_lines: Vec<&str> = actual.split('\n').collect();
    for (i, (e, a)) in expected_lines.iter().zip(actual_lines.iter()).enumerate() {
        if e != a {
            return Some((i + 1, e.to_string(), a.to_string()));
        }
    }
    if expected_lines.len() == actual_lines.len() {
        return None;
    }
    let line = expected_lines.len().min(actual_lines.len()) + 1;
    let expected = expected_lines
        .get(line - 1)
        .map_or_else(|| END.into(), |s| s.to_string());
    let actual = actual_lines
        .get(line - 1)
        .map_or_else(|| END.into(), |s| s.to_string());
    Some((line, expected, actual))
}

/// Asserts the exact first difference between the fixture bytes and the bytes the writer produces:
/// the line number, the fixture text, and the written text. A change that moves the first
/// difference (a new fixture, a field reorder, a serializer change above the pinned line) fails
/// here with the new first difference; the reorder tests pair this with a whole-file line
/// comparison. A file that becomes byte-identical also fails, telling whoever made it match to
/// assert full equality instead.
fn assert_first_difference(
    name: &str,
    expected: &[u8],
    actual: &[u8],
    line: usize,
    expected_line: &str,
    actual_line: &str,
) {
    let expected = String::from_utf8_lossy(expected);
    let actual = String::from_utf8_lossy(actual);
    let Some((l, e, a)) = first_line_difference(&expected, &actual) else {
        panic!("{name} is now byte-identical: assert full equality instead");
    };
    let found = format!("{name} first differs at line {l}: fixture |{e}|, written |{a}|");
    assert_eq!(l, line, "{found}");
    assert_eq!(e, expected_line, "{found}");
    assert_eq!(a, actual_line, "{found}");
}

/// The bytes' lines, split on `\n` as `first_line_difference` splits them: the empty string after
/// a trailing newline is its own line.
fn split_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split('\n')
        .map(|line| line.to_string())
        .collect()
}

/// Removes and returns the file's single `ApplicationVersion` line, so the line comparison covers
/// the reorder only (the uploaders writer rewrites that value on purpose).
fn take_application_version_line(lines: &mut Vec<String>) -> String {
    let positions: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| line.contains("\"ApplicationVersion\"").then_some(i))
        .collect();
    assert_eq!(
        positions.len(),
        1,
        "expected exactly one ApplicationVersion line"
    );
    lines.remove(positions[0])
}

/// One trailing comma stripped from each line: a key the reorder moves to or from an object's
/// last, comma-less position differs only by that comma, and stripping it turns the reorder into
/// a pure permutation of the same lines.
fn without_trailing_commas(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .map(|line| match line.strip_suffix(',') {
            Some(stripped) => stripped.to_string(),
            None => line,
        })
        .collect()
}

/// Asserts that the reorder is line-preserving: with one trailing comma stripped from each line
/// (`without_trailing_commas`), the two line lists, sorted, are equal — the same lines, including
/// repeats, in a different order. Paired with the first-difference pin, a change to either side
/// fails unless it leaves both the pinned line and this multiset intact; a value, indent or
/// formatting change anywhere in the file fails here, with the offending lines named.
fn assert_same_lines_reordered(name: &str, expected: Vec<String>, actual: Vec<String>) {
    let mut expected = without_trailing_commas(expected);
    let mut actual = without_trailing_commas(actual);
    expected.sort();
    actual.sort();
    if expected == actual {
        return;
    }
    // Name the lines whose counts differ, instead of dumping two whole sorted files.
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for line in &expected {
        counts.entry(line.as_str()).or_insert((0, 0)).0 += 1;
    }
    for line in &actual {
        counts.entry(line.as_str()).or_insert((0, 0)).1 += 1;
    }
    let mut differing: Vec<String> = Vec::new();
    for (line, (in_fixture, in_written)) in counts {
        if in_fixture != in_written {
            differing.push(format!(
                "{in_fixture}x fixture, {in_written}x written: |{line}|"
            ));
        }
    }
    panic!(
        "{name} is not a reorder of the same lines: {}",
        differing.join("; ")
    );
}

#[test]
fn byte_roundtrip_application_config() {
    let text = APPLICATION_CONFIG.trim_start_matches('\u{feff}');
    let config: ApplicationConfig = serde_json::from_str(text).unwrap();
    let actual = settings_save_bytes("application-config", &config);
    // Not byte-identical: key order only. `CustomTimeZone` is not modelled, so it round trips
    // through a sorted map and comes back alphabetical (`AdjustmentRules` first) instead of the C#
    // order the fixture has (`Id` first); and the unmodelled top-level fields (`ProxySettings`,
    // `ExperimentalFeatures`, `LastUpdateCheckUtc`) move to the end of the file, alphabetically,
    // with `ProxySettings`' own keys re-sorted too. 18 of 498 lines differ; every value, null,
    // number and the 2-space indentation match. Two assertions pin that: the first differing
    // line, and the sorted line multiset (the same lines, a different order).
    //
    // Whether the unmodelled fields keep the file's order depends on how the build is configured:
    // when another crate in the workspace turns on `serde_json`'s `preserve_order` (Cargo unifies
    // the feature, so `cargo test --workspace` has it and `cargo test -p sharex-uploaders` does
    // not), the writer keeps the order and the bytes are identical. Both are fine for C#.
    if actual == fixture_bytes(APPLICATION_CONFIG) {
        return;
    }
    assert_first_difference(
        "ApplicationConfig.json",
        &fixture_bytes(APPLICATION_CONFIG),
        &actual,
        264,
        r#"        "Id": "UTC","#,
        r#"        "AdjustmentRules": null,"#,
    );
    assert_same_lines_reordered(
        "ApplicationConfig.json",
        split_lines(&fixture_bytes(APPLICATION_CONFIG)),
        split_lines(&actual),
    );
}

#[test]
fn byte_roundtrip_hotkeys_config() {
    let text = HOTKEYS_CONFIG.trim_start_matches('\u{feff}');
    let config: HotkeysConfig = serde_json::from_str(text).unwrap();
    let actual = settings_save_bytes("hotkeys-config", &config);
    // Byte-identical after the BOM strip: field order, 2-space indent, nulls, numbers and no
    // trailing newline all match what C# Newtonsoft wrote — for `settings::save_private` on the loaded
    // struct only. The app's save (`AppState::save`) stamps `ApplicationVersion` to 22.5.0 on the
    // config and runs `task_settings.cleanup()` on every hotkey before calling `settings::save_private`,
    // as C# `SettingsBase.Save` stamps the version, so the file the app writes differs in at
    // least the version line.
    assert_eq!(actual, fixture_bytes(HOTKEYS_CONFIG));
}

#[test]
fn byte_roundtrip_uploaders_config() {
    let text = UPLOADERS_CONFIG.trim_start_matches('\u{feff}');
    let mut config: UploadersConfig = serde_json::from_str(text).unwrap();
    let actual = uploaders_save_bytes("uploaders-config", &mut config);
    // Not byte-identical: key order only. The struct's declaration order diverges from the C#
    // declaration order the fixture was written in, so 239 of 282 lines sit at different
    // positions (the file ends at the FTP fields instead of `ApplicationVersion`, and the Photobucket accounts, which
    // this port has no uploader for, are kept as unknown keys after the known ones). Every value
    // round trips — crates/sharex-uploaders/tests/it/config_roundtrip.rs pins that at the value
    // level — and two assertions pin the bytes: the first differing line, and the sorted line
    // multiset (the same lines, a different order).
    assert_first_difference(
        "UploadersConfig.json",
        &fixture_bytes(UPLOADERS_CONFIG),
        &actual,
        31,
        r#"  "PhotobucketOAuthInfo": null,"#,
        r#"  "CheveretoUploader": {"#,
    );
    assert_same_lines_reordered(
        "UploadersConfig.json",
        split_lines(&fixture_bytes(UPLOADERS_CONFIG)),
        split_lines(&actual),
    );
}

#[test]
fn byte_roundtrip_uploaders_config_accounts() {
    let text = UPLOADERS_ACCOUNTS.trim_start_matches('\u{feff}');
    let mut config: UploadersConfig = serde_json::from_str(text).unwrap();
    let actual = uploaders_save_bytes("uploaders-accounts", &mut config);
    // Not byte-identical: the same whole-file key order difference as `UploadersConfig.json`
    // (277 of 350 lines), plus one value change: `UploadersConfig::save` rewrites
    // `ApplicationVersion` from the fixture's `18.0.1` to this port's `22.5.0`, exactly as C#
    // `SettingsBase.Save` stamps the saving app's version, so that line is churn C# itself
    // produces on save. The OAuth secrets and tokens stay inline (the legacy-file guard). That
    // one line is pinned exactly on both sides and dropped from the line comparison, which then
    // enforces the same as in `UploadersConfig.json`: the first differing line, and the sorted
    // line multiset (the same lines, a different order).
    assert_first_difference(
        "UploadersConfig.accounts.json",
        &fixture_bytes(UPLOADERS_ACCOUNTS),
        &actual,
        42,
        r#"  "PhotobucketOAuthInfo": null,"#,
        r#"  "CheveretoUploader": {"#,
    );
    let mut fixture = split_lines(&fixture_bytes(UPLOADERS_ACCOUNTS));
    let mut written = split_lines(&actual);
    assert_eq!(
        take_application_version_line(&mut fixture),
        r#"  "ApplicationVersion": "18.0.1","#,
        "the fixture's ApplicationVersion line"
    );
    assert_eq!(
        take_application_version_line(&mut written),
        format!(r#"  "ApplicationVersion": "{}","#, sharex_core::settings::SHAREX_VERSION),
        "the written file's ApplicationVersion line"
    );
    assert_same_lines_reordered("UploadersConfig.accounts.json", fixture, written);
}

#[test]
fn byte_roundtrip_hosted_sxcu() {
    let item = CustomUploaderItem::from_json(SXCU).unwrap();
    let actual = item.to_json().into_bytes();
    // Not byte-identical for one reason only: the fixture ends with a newline, and `to_json`
    // (serde_json, like Newtonsoft's `SerializeObject`) writes none. All 15 content lines are
    // equal, so the first difference is the fixture's line 16, the empty string after its final
    // newline, against the output's end.
    assert_first_difference("Hosted.sxcu", &fixture_bytes(SXCU), &actual, 16, "", END);
}

/// The text of the `"FTPAccountList": [...]` entry, as written.
fn ftp_account_list_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let start = text.find("  \"FTPAccountList\": [").expect("the file has FTPAccountList");
    let end = text[start..].find("\n  ],\n").expect("the list ends") + start + "\n  ],\n".len();
    text[start..end].to_string()
}

#[test]
fn ftp_accounts_are_written_byte_for_byte_as_the_fixture_holds_them() {
    // The fixture's list has a populated FTPS account (all fields, the get-only FTPAddress and Preview* keys between
    // HttpHomePathNoExtension and FTPSEncryption) and an SFTP one with null Name, Host and SubFolderPath and a key this
    // port does not know. The list as a string, not as values: key order, nulls, escapes and indentation.
    let text = UPLOADERS_ACCOUNTS.trim_start_matches('\u{feff}');
    let mut config: UploadersConfig = serde_json::from_str(text).unwrap();
    assert_eq!(config.ftp_account_list.len(), 2);
    let actual = uploaders_save_bytes("uploaders-ftp-accounts", &mut config);
    assert_eq!(ftp_account_list_text(&actual), ftp_account_list_text(&fixture_bytes(UPLOADERS_ACCOUNTS)));
}

#[test]
fn a_null_in_an_ftp_account_never_fails_the_whole_config() {
    let text = r#"{ "FTPAccountList": [ { "Port": null, "IsActive": null, "HttpHomePathNoExtension": null, "Protocol": null } ] }"#;
    let config: UploadersConfig = serde_json::from_str(text).unwrap();
    let a = &config.ftp_account_list[0];
    assert_eq!((a.port, a.is_active, a.http_home_path_auto_add_sub_folder_path), (21, false, true));
}
