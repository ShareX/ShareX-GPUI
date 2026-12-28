//! The settings files, read and written like ShareX's `SettingsBase`: JSON with PascalCase names, saved
//! through a `.temp` file with the previous file kept in `Backup`, a weekly backup, and loading that falls back
//! to the temp file, the backup and the latest weekly backup.

pub mod application;
pub mod compat;
pub mod history;
pub mod hotkeys;
pub mod photo_editor;
pub mod task;
pub mod transfer;

pub use application::{ApplicationConfig, ClipboardFormat, QuickTaskInfo, ThemeOptions};
pub use history::{HistoryColumnSettings, HistorySettings, ImageHistorySettings, WindowState};
pub use hotkeys::{HotkeyId, HotkeyOrigin, HotkeySettings, HotkeysConfig};
pub use task::*;
pub use transfer::strip_bom;

use crate::files::{file_name, with_suffix};
use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

/// The ShareX version this port writes into `ApplicationVersion`, so ShareX reads the files as its own.
pub const SHAREX_VERSION: &str = "22.5.0";

/// What [`load_reported`] found: whether the file itself could be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadReport {
    /// Why the file could not be read, when it exists but neither a strict nor a lenient read worked. The settings
    /// then came from `.temp`, a backup or the defaults, and the next save replaces the file, so the caller keeps a
    /// copy of it ([`preserve_unreadable`]) and tells the user.
    pub unreadable: Option<String>,
}

/// Loads `path`, falling back to `path.temp`, `<backup>/<name>` and the latest weekly backup; the default
/// when none can be read.
pub fn load<T: DeserializeOwned + Default>(path: &Path, backup_folder: Option<&Path>) -> T {
    load_reported(path, backup_folder).0
}

/// [`load`], also saying whether the file itself could be read.
pub fn load_reported<T: DeserializeOwned + Default>(path: &Path, backup_folder: Option<&Path>) -> (T, LoadReport) {
    load_candidates(path, backup_folder, &mut |value| Ok(serde_json::from_value(value)?))
}

/// [`load_reported`], building the settings from each candidate's JSON value with `parse`, which may change the value
/// before it is deserialized (for example to read values a legacy file stores encrypted). A candidate whose `parse`
/// fails is skipped like one that is not valid JSON.
pub fn load_with_reported<T: Default>(
    path: &Path,
    backup_folder: Option<&Path>,
    mut parse: impl FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> (T, LoadReport) {
    load_candidates(path, backup_folder, &mut parse)
}

/// The paths (object keys from the root) of every object member whose value is `null`, at any depth. `null` items
/// of arrays are not listed: removing one would move the items after it, and settings point at list items by their
/// position (`FTPSelectedImage`, `SelectedCustomUploaderImage`, the task overrides).
pub fn null_members(value: &serde_json::Value) -> Vec<Vec<NullStep>> {
    paths_to(value, &|step, v| v.is_null() && matches!(step, NullStep::Key(_)))
}

/// The paths of the object members and array items in `value`, at any depth, that `wanted` takes.
fn paths_to(value: &serde_json::Value, wanted: &dyn Fn(&NullStep, &serde_json::Value) -> bool) -> Vec<Vec<NullStep>> {
    type Paths = Vec<Vec<NullStep>>;
    fn visit(step: NullStep, value: &serde_json::Value, wanted: &dyn Fn(&NullStep, &serde_json::Value) -> bool, path: &mut Vec<NullStep>, out: &mut Paths) {
        let found = wanted(&step, value);
        path.push(step);
        if found {
            out.push(path.clone());
        } else {
            walk(value, wanted, path, out);
        }
        path.pop();
    }
    fn walk(value: &serde_json::Value, wanted: &dyn Fn(&NullStep, &serde_json::Value) -> bool, path: &mut Vec<NullStep>, out: &mut Paths) {
        match value {
            serde_json::Value::Object(map) => map.iter().for_each(|(k, v)| visit(NullStep::Key(k.clone()), v, wanted, path, out)),
            serde_json::Value::Array(items) => items.iter().enumerate().for_each(|(i, v)| visit(NullStep::Index(i), v, wanted, path, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, wanted, &mut Vec::new(), &mut out);
    out
}

/// One step of a [`null_members`] path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum NullStep {
    Key(String),
    Index(usize),
}

/// The paths of every text value in `value` that is one of `names`, at any depth: object members and array items.
fn text_values(value: &serde_json::Value, names: &[String]) -> Vec<Vec<NullStep>> {
    paths_to(value, &|_, v| matches!(v, serde_json::Value::String(s) if names.contains(s)))
}

/// `value` without the members at `paths` (each a [`null_members`] or [`text_values`] path of `value`). An array item
/// is removed too, and the items after it move up; the paths are applied last first, so each still points at its
/// item.
fn without_members(value: &serde_json::Value, paths: &[&Vec<NullStep>]) -> serde_json::Value {
    fn parent<'a>(node: &'a mut serde_json::Value, steps: &[NullStep]) -> Option<&'a mut serde_json::Value> {
        let Some((step, rest)) = steps.split_first() else { return Some(node) };
        let child = match (step, node) {
            (NullStep::Key(k), serde_json::Value::Object(m)) => m.get_mut(k)?,
            (NullStep::Index(i), serde_json::Value::Array(a)) => a.get_mut(*i)?,
            _ => return None,
        };
        parent(child, rest)
    }
    let mut out = value.clone();
    let mut paths = paths.to_vec();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    for path in paths {
        match (path.split_last(), path.split_last().and_then(|(_, parents)| parent(&mut out, parents))) {
            (Some((NullStep::Key(last), _)), Some(serde_json::Value::Object(m))) => {
                m.remove(last);
            }
            (Some((NullStep::Index(i), _)), Some(serde_json::Value::Array(a))) if *i < a.len() => {
                a.remove(*i);
            }
            _ => {}
        }
    }
    out
}

/// The smallest document that holds the member at `path` (a [`null_members`] path): each object on the way keeps
/// only the key on the path, each array only the item on it. With `with_null` the member is there as `null`, else its
/// object is left without it. The settings structs fill everything else with their defaults.
fn skeleton(path: &[NullStep], with_null: bool) -> serde_json::Value {
    use serde_json::Value;
    let Some((NullStep::Key(last), parents)) = path.split_last() else { return Value::Null };
    let mut node = serde_json::Map::new();
    if with_null {
        node.insert(last.clone(), Value::Null);
    }
    let mut node = Value::Object(node);
    for step in parents.iter().rev() {
        node = match step {
            NullStep::Key(k) => Value::Object(serde_json::Map::from_iter([(k.clone(), node)])),
            NullStep::Index(_) => Value::Array(vec![node]),
        };
    }
    node
}

/// The `null`s to remove from `value`: all of `fixed`, and of `candidates` those the parse refuses, found by putting
/// `candidates` back a group at a time and halving a group the parse refuses. `None` when removing all of them does
/// not parse either. A group goes back only when the parse then succeeds, so the set returned parses.
fn refused_nulls<'a, T>(
    value: &serde_json::Value,
    fixed: Vec<&'a Vec<NullStep>>,
    candidates: Vec<&'a Vec<NullStep>>,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> Option<Vec<&'a Vec<NullStep>>> {
    let all: Vec<&Vec<NullStep>> = fixed.iter().chain(&candidates).copied().collect();
    parse(without_members(value, &all)).ok()?;
    let mut refused = fixed;
    let mut pending = if candidates.is_empty() { Vec::new() } else { vec![candidates] };
    // Invariant: removing `refused` and every pending group parses.
    while let Some(group) = pending.pop() {
        let others: Vec<&Vec<NullStep>> = refused.iter().copied().chain(pending.iter().flatten().copied()).collect();
        if parse(without_members(value, &others)).is_ok() {
            continue;
        }
        if group.len() == 1 {
            refused.extend(group);
        } else {
            let mut first = group;
            let second = first.split_off(first.len() / 2);
            pending.push(first);
            pending.push(second);
        }
    }
    Some(refused)
}

/// Builds the settings from `value`: as it is first, so a file the structs read keeps every value exactly. If that
/// fails, without the `null` members the settings types refuse, so each of those takes its default.
///
/// Json.NET writes `null` for every reference-type member that has no value, and `SettingsBase` reads a value it
/// cannot convert by keeping that member's default (`SettingsBase.cs`, the `Error converting value` handler). Most
/// text and list members are plain `String` and `Vec` here, which refuse a `null`, and one refused value refused the
/// whole file. Real 22.5 files have them: a GitHub token's `refresh_token`, a Flickr account's `ConsumerPrivateKey`,
/// and every `[JsonEncrypt]` value that could not be decrypted on this computer.
///
/// Only the refused `null`s go: a `null` a member reads as "none" (`Option`, such as a hotkey's `ImageSettings`, which
/// then follows the defaults) and one in a member kept as raw JSON stay. Array items are never removed
/// ([`null_members`]). Each `null` is first tried on its own in the smallest document that holds it ([`skeleton`]):
/// cheap, and without the file's encrypted values, so a file with hundreds of `null`s costs two parses of the whole
/// file. A `null` that cannot be judged that way (its object does not parse alone), or a result the whole file does
/// not confirm, is settled by putting `null`s back a group at a time ([`refused_nulls`]). The first error is returned
/// when no removal helps.
///
/// The same handler keeps a member's default when its enum name is one this version does not know (a file from a
/// later ShareX), and leaves such an item out of a list. The enums read an unknown name as their first value and note
/// it ([`crate::serde_enum::recording`]); when a read noted one, the text values with that name which the enums refuse
/// ([`crate::serde_enum::strict`]) are found as the refused `null`s are, and removed, so each member takes its default
/// ([`without_unknown_names`]).
pub fn parse_value<T>(
    value: serde_json::Value,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let (first, unknown) = crate::serde_enum::recording(|| parse(value.clone()));
    // A read that stopped at a refused `null` may not have reached an unknown name after it (members are read in key
    // order), so the names are also noted while the `null`s are repaired.
    let (result, unknown, nulls) = match first {
        Err(strict) => {
            let (result, more) = crate::serde_enum::recording(|| without_refused_nulls_after(value.clone(), strict, parse));
            let mut unknown = unknown;
            for name in more {
                if !unknown.contains(&name) {
                    unknown.push(name);
                }
            }
            (result, unknown, true)
        }
        ok => (ok, unknown, false),
    };
    if !unknown.is_empty()
        && let Some(value) = without_unknown_names(&value, &unknown, nulls, parse)
    {
        return without_refused_nulls(value, parse);
    }
    result
}

/// `value` without the text values the enums refuse as unknown names (`unknown`, noted while reading it), so each of
/// those members takes its default and each such list item is left out. `None` when none is refused, or when the file
/// does not read without them. With `nulls` (the file has `null`s the settings refuse) each try is read without those
/// ([`without_refused_nulls`]); without, a plain read is enough, as removing a name never adds a refused `null`.
fn without_unknown_names<T>(
    value: &serde_json::Value,
    unknown: &[String],
    nulls: bool,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> Option<serde_json::Value> {
    let candidates = text_values(value, unknown);
    let mut read = |v: serde_json::Value| if nulls { without_refused_nulls(v, parse) } else { parse(v) };
    let found = crate::serde_enum::strict(|| refused_nulls(value, Vec::new(), candidates.iter().collect(), &mut read))?;
    if found.is_empty() {
        return None;
    }
    log::warn!("settings read with {} unknown enum value(s) as their member's default: {unknown:?}", found.len());
    Some(without_members(value, &found))
}

/// [`parse_value`] of `value` for its `null`s alone: as it is, else without the `null`s the settings refuse.
fn without_refused_nulls<T>(
    value: serde_json::Value,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    match parse(value.clone()) {
        Ok(v) => Ok(v),
        Err(strict) => without_refused_nulls_after(value, strict, parse),
    }
}

/// [`without_refused_nulls`] once reading `value` as it is failed with `strict`.
fn without_refused_nulls_after<T>(
    value: serde_json::Value,
    strict: anyhow::Error,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let nulls = null_members(&value);
    if nulls.is_empty() {
        return Err(strict);
    }
    let (mut refused, mut unknown) = (Vec::new(), Vec::new());
    for path in &nulls {
        if parse(skeleton(path, false)).is_err() {
            unknown.push(path);
        } else if parse(skeleton(path, true)).is_err() {
            refused.push(path);
        }
    }
    let found = refused_nulls(&value, refused, unknown, parse)
        .or_else(|| refused_nulls(&value, Vec::new(), nulls.iter().collect(), parse));
    let Some(found) = found else { return Err(strict) };
    let result = parse(without_members(&value, &found));
    if result.is_ok() {
        log::warn!("settings read without {} null value(s) the settings refuse: {strict:#}", found.len());
    }
    result.map_err(|_| strict)
}

/// Keeps a copy of a settings file that could not be read ([`LoadReport::unreadable`]) as
/// `<folder>/<name>.unreadable-yyyy-MM-dd-HHmmss`, so the save that replaces it (and the backups that rotate after it)
/// never loses the user's only copy. The name does not start with `<stem>-`, so it is never taken for a weekly backup
/// nor removed by the backup clean-up. A copy with the same content already there is reused, so a file that stays
/// unreadable is kept once. The copy is readable by its owner only, as it may hold passwords.
pub fn preserve_unreadable(path: &Path, folder: &Path) -> anyhow::Result<PathBuf> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let name = file_name(path);
    let prefix = format!("{name}.unreadable-");
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let existing = entry.path();
            if entry.file_name().to_string_lossy().starts_with(&prefix)
                && entry.file_type().is_ok_and(|t| t.is_file())
                && std::fs::read(&existing).is_ok_and(|b| b == bytes)
            {
                return Ok(existing);
            }
        }
    }
    crate::sys::create_dir_all_owner_only(folder).with_context(|| format!("creating {}", folder.display()))?;
    let mut target = folder.join(format!("{prefix}{}", chrono::Local::now().format("%Y-%m-%d-%H%M%S")));
    let mut n = 1;
    while target.exists() {
        n += 1;
        target = folder.join(format!("{prefix}{}-{n}", chrono::Local::now().format("%Y-%m-%d-%H%M%S")));
    }
    copy_owner_only(path, &target).with_context(|| format!("writing {}", target.display()))?;
    Ok(target)
}

fn load_candidates<T: Default>(
    path: &Path,
    backup_folder: Option<&Path>,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> (T, LoadReport) {
    let mut report = LoadReport::default();
    let mut candidates = vec![path.to_path_buf(), with_suffix(path, ".temp")];
    if let (Some(folder), Some(name)) = (backup_folder, path.file_name()) {
        candidates.push(folder.join(name));
        if let (Some(stem), Some(ext)) = (path.file_stem(), path.extension())
            && let Ok(entries) = std::fs::read_dir(folder)
        {
            let (stem, ext) = (stem.to_string_lossy(), ext.to_string_lossy());
            // `GetFiles(backupFolder, name + "-*")`, kept to the weekly backups' own names: the prefix alone also took
            // another file's backups (`UploadersConfig-mypc.json`, which sorts after every date) and a `.temp` cut
            // short. The names sort by date.
            let weekly = entries.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| is_weekly_backup(&n.to_string_lossy(), &stem, &ext)));
            candidates.extend(weekly.max());
        }
    }
    for (i, candidate) in candidates.into_iter().enumerate() {
        match read(&candidate, parse) {
            Ok(Some(v)) => {
                log::info!("settings loaded: {}", candidate.display());
                return (v, report);
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("settings load failed: {}: {e:#}", candidate.display());
                // An empty file (a save cut short) holds nothing to lose.
                if i == 0 && std::fs::read_to_string(&candidate).map_or(true, |t| !strip_bom(&t).trim().is_empty()) {
                    report.unreadable = Some(format!("{e:#}"));
                }
            }
        }
    }
    log::info!("settings not found, using defaults: {}", path.display());
    (T::default(), report)
}

/// Whether `name` is a weekly backup of `stem`.`ext` ([`backup_weekly`]): `{stem}-YYYY-MM-Www.{ext}`.
fn is_weekly_backup(name: &str, stem: &str, ext: &str) -> bool {
    let Some(date) = name.strip_prefix(stem).and_then(|n| n.strip_prefix('-')).and_then(|n| n.strip_suffix(ext)).and_then(|n| n.strip_suffix('.')) else {
        return false;
    };
    let b = date.as_bytes();
    b.len() == 11
        && b.iter().enumerate().all(|(i, c)| match i {
            4 => *c == b'-',
            7 => *c == b'-',
            8 => *c == b'W',
            _ => c.is_ascii_digit(),
        })
}

fn read<T>(path: &Path, parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>) -> anyhow::Result<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)?;
    let text = strip_bom(&text);
    if text.trim().is_empty() {
        anyhow::bail!("file is empty");
    }
    let value: serde_json::Value = serde_json::from_str(text)?;
    Ok(Some(parse_value(value, parse)?))
}

/// `stored` with what changed from `opened` to `now`: what a window that was opened with a copy of some settings writes
/// back. What another window changed meanwhile stays. C# shares one object between them.
pub fn with_changes<T: Serialize + DeserializeOwned + Clone>(opened: &T, now: &T, stored: &T) -> T {
    let members = |settings: &T| match serde_json::to_value(settings) {
        Ok(serde_json::Value::Object(members)) => Some(members),
        _ => None,
    };
    let (Some(opened), Some(changed), Some(mut merged)) = (members(opened), members(now), members(stored)) else { return now.clone() };
    merged.extend(changed.into_iter().filter(|(name, value)| opened.get(name) != Some(value)));
    serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_else(|_| now.clone())
}

/// Saves `value` to `path` through `path.temp`, moving the previous file to `backup_folder` and making a
/// weekly backup there. Settings hold secrets (the passwords and tokens of the destinations): on Unix the file, the
/// file it is written through and the backups are readable by their owner only (`0600`), so another user of the
/// computer cannot read them.
pub fn save_private<T: Serialize>(
    value: &T,
    path: &Path,
    backup_folder: Option<&Path>,
) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(value)?;
    // A file that is a link (into a synced folder, or a dotfiles one) is written where it leads: the rename would put a
    // plain file in the link's place, and what it led to would get no more changes.
    let linked = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()).then(|| std::fs::canonicalize(path).ok()).flatten();
    let target = linked.as_deref().unwrap_or(path);
    let temp = with_suffix(target, ".temp");
    crate::sys::write_owner_only(&temp, json.as_bytes())
        .with_context(|| format!("writing {}", temp.display()))?;
    if path.exists()
        && let (Some(folder), Some(name)) = (backup_folder, path.file_name())
    {
        backup_to(path, folder, &folder.join(name));
    }
    sharex_files::rename(&temp, target).with_context(|| format!("replacing {}", target.display()))?;
    crate::sys::set_owner_only_permissions(target)
        .with_context(|| format!("setting permissions on {}", target.display()))?;
    if let Some(folder) = backup_folder {
        backup_weekly(path, folder);
        tighten_backups(path, folder);
    }
    Ok(())
}

/// Restricts a Backup folder an earlier build made, and the weekly backups of `path` in it, to their owner
/// (`create_dir_all_owner_only` only sets the mode of a folder it creates). A failure is logged, not an error: the
/// settings are saved by now. Once per file and run: the backups made after it are owner-only from the start, and a
/// save (three files after every task, with Save settings after task completed) need not list the folder again.
fn tighten_backups(path: &Path, folder: &Path) {
    static TIGHTENED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<(PathBuf, PathBuf)>>> = std::sync::OnceLock::new();
    if !TIGHTENED.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert((path.to_path_buf(), folder.to_path_buf())) {
        return;
    }
    let (Some(stem), Some(ext)) = (path.file_stem(), path.extension()) else {
        return;
    };
    if !folder.is_dir() {
        return;
    }
    if let Err(e) = crate::sys::set_owner_only_dir_permissions(folder) {
        log::warn!("setting permissions on {}: {e}", folder.display());
    }
    let prefix = format!("{}-", stem.to_string_lossy());
    let suffix = format!(".{}", ext.to_string_lossy());
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => return log::warn!("reading {}: {e}", folder.display()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // `file_type` does not follow links, so a link's target keeps its mode.
        if name.starts_with(&prefix)
            && name.ends_with(&suffix)
            && entry.file_type().is_ok_and(|t| t.is_file())
            && let Err(e) = crate::sys::set_owner_only_permissions(&entry.path())
        {
            log::warn!("setting permissions on {}: {e}", entry.path().display());
        }
    }
}

/// Copies `src` onto `dst` atomically through a fresh owner-only sibling `.temp` file, so an existing world-readable
/// `dst` inode is never overwritten in place.
fn copy_owner_only(src: &Path, dst: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(src)?;
    let temp = with_suffix(dst, ".temp");
    crate::sys::write_owner_only(&temp, &bytes)?;
    if let Err(e) = sharex_files::rename(&temp, dst) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    crate::sys::set_owner_only_permissions(dst)
}

/// Copies `path` to `target` in the Backup `folder`, owner-only. A backup is a convenience: a failure (a read-only or
/// full Backup drive, a locked file) is logged and the save goes on, so it never keeps the settings from being saved. A
/// failed owner-only copy leaves nothing readable by others behind (`copy_owner_only`).
fn backup_to(path: &Path, folder: &Path, target: &Path) {
    if let Err(e) = crate::sys::create_dir_all_owner_only(folder).and_then(|()| copy_owner_only(path, target)) {
        log::warn!("Could not back up {} to {}: {e}", path.display(), target.display());
    }
}

/// `FileHelpers.BackupFileWeekly`: `<name>-yyyy-MM-Www.json`, once per week.
fn backup_weekly(path: &Path, folder: &Path) {
    let (Some(stem), Some(ext)) = (path.file_stem(), path.extension()) else {
        return;
    };
    let now = chrono::Local::now();
    let week = crate::name_parser::week_of_year(now.date_naive());
    let name = format!(
        "{}-{}-W{:02}.{}",
        stem.to_string_lossy(),
        now.format("%Y-%m"),
        week,
        ext.to_string_lossy()
    );
    let target = folder.join(name);
    if !target.exists() {
        backup_to(path, folder, &target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_writes_back_only_what_it_changed() {
        use super::photo_editor::EditorSettings;
        let opened = EditorSettings::default();
        let (mut first, mut second) = (opened.clone(), opened.clone());
        first.grid_subdivisions += 1;
        second.grid_spacing += 7.5;
        second.recent_files = vec!["a.png".into()];
        let stored = with_changes(&opened, &second, &opened);
        assert_eq!(stored, second);
        let stored = with_changes(&opened, &first, &stored);
        assert_eq!(stored, EditorSettings { grid_subdivisions: first.grid_subdivisions, ..second });
    }

    #[test]
    fn only_dated_backups_count_as_weekly() {
        assert!(is_weekly_backup("UploadersConfig-2026-12-W50.json", "UploadersConfig", "json"));
        assert!(!is_weekly_backup("UploadersConfig-mypc.json", "UploadersConfig", "json"));
        assert!(!is_weekly_backup("UploadersConfig-mypc-2026-12-W50.json", "UploadersConfig", "json"));
        assert!(!is_weekly_backup("UploadersConfig-2026-12-W50.json.temp", "UploadersConfig", "json"));
    }

    /// A settings file linked into a synced folder stays a link, and the file there is the one that changes.
    #[test]
    fn a_linked_settings_file_is_written_where_it_leads() {
        let dir = crate::test_support::temp_dir("settings-link");
        let (synced, backup) = (dir.join("synced"), dir.join("Backup"));
        std::fs::create_dir_all(&synced).unwrap();
        let (real, link) = (synced.join("real.json"), dir.join("Config.json"));
        std::fs::write(&real, "1").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // Windows lets only some users make links.
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&real, &link).is_err() {
            return;
        }
        save_private(&2, &link, Some(&backup)).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "2");
        assert_eq!(std::fs::read_to_string(backup.join("Config.json")).unwrap(), "1");
        assert_eq!(std::fs::read_dir(&synced).unwrap().count(), 1);
        // One that leads nowhere is replaced.
        std::fs::remove_file(&real).unwrap();
        save_private(&3, &link, None).unwrap();
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "3");
    }

    #[test]
    fn either_the_json_key_or_the_policy_disables_the_update_check() {
        use super::application::update_check_disabled;
        assert!(!update_check_disabled(false, || false));
        assert!(update_check_disabled(false, || true));
        assert!(update_check_disabled(true, || panic!("the policy is not needed")));
        // Off Windows there is no policy, so the JSON key alone decides.
        if !cfg!(windows) {
            assert!(!ApplicationConfig::default().disable_update_check());
            let on: ApplicationConfig = serde_json::from_str(r#"{"DisableUpdateCheck":true}"#).unwrap();
            assert!(on.disable_update_check());
        }
    }

    #[test]
    fn disable_update_check_is_read_and_kept_from_a_legacy_file() {
        assert!(!ApplicationConfig::default().disable_update_check_key());
        let on: ApplicationConfig = serde_json::from_str(r#"{"AutoCheckUpdate":true,"DisableUpdateCheck":true}"#).unwrap();
        assert!(on.disable_update_check_key());
        let written = serde_json::to_value(&on).unwrap();
        assert_eq!(written["DisableUpdateCheck"], serde_json::json!(true));
        let again: ApplicationConfig = serde_json::from_value(written).unwrap();
        assert!(again.disable_update_check_key());
        let off: ApplicationConfig = serde_json::from_str(r#"{"DisableUpdateCheck":false}"#).unwrap();
        assert!(!off.disable_update_check_key());
    }

    #[test]
    fn disable_update_check_reads_values_like_convert_to_boolean() {
        let read = |v: &str| {
            let c: ApplicationConfig = serde_json::from_str(&format!(r#"{{"DisableUpdateCheck":{v}}}"#)).unwrap();
            c.disable_update_check_key()
        };
        for on in ["true", "1", "2", "-1", "1.5", r#""true""#, r#""TRUE""#, r#""True""#] {
            assert!(read(on), "{on}");
        }
        for off in ["false", "0", "0.0", "null", r#""false""#, r#""0""#, r#""""#, r#""yes""#, "[]", "{}"] {
            assert!(!read(off), "{off}");
        }
        assert!(!serde_json::from_str::<ApplicationConfig>("{}").unwrap().disable_update_check_key());
    }

    #[test]
    fn application_config_round_trips_unknown_fields() {
        let json = r#"{"DefaultTaskSettings":{"AfterCaptureJob":"SaveImageToFile","Job":"None","SomethingNew":{"A":1},
            "CaptureSettings":{"ShowCursor":false,"FFmpegOptions":{"VideoCodec":"libx264"}}},
            "TaskViewMode":"ListView","SomethingNewAtTheTop":[1,2],"ThumbnailSize":"100, 80"}"#;
        let c: ApplicationConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            c.default_task_settings.after_capture_job,
            crate::AfterCaptureTasks::SaveImageToFile
        );
        assert!(!c.default_task_settings.capture().show_cursor);
        assert_eq!(c.task_view_mode, crate::TaskViewMode::ListView);
        assert_eq!(c.thumbnail_size.width, 100);
        let out = serde_json::to_value(&c).unwrap();
        assert_eq!(out["SomethingNewAtTheTop"], serde_json::json!([1, 2]));
        assert_eq!(out["DefaultTaskSettings"]["SomethingNew"]["A"], 1);
        assert_eq!(
            out["DefaultTaskSettings"]["CaptureSettings"]["FFmpegOptions"]["VideoCodec"],
            "libx264"
        );
    }

    #[test]
    fn hotkeys_default_and_resolve() {
        let h = HotkeysConfig::default();
        let json = serde_json::to_string(&h).unwrap();
        assert!(json.contains("\"Hotkey\":\"PrintScreen, Control\""));
        assert!(json.contains("\"GeneralSettings\":null"));
        let back: HotkeysConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hotkeys.len(), 5);
        let defaults = TaskSettings::default();
        let resolved = back.hotkeys[0].task_settings.resolved(&defaults);
        assert_eq!(resolved.job, crate::HotkeyType::RectangleRegion);
        assert!(resolved.capture_settings.is_some());
    }

    #[test]
    fn null_members_are_found_at_any_depth_and_array_items_are_not() {
        let v = serde_json::json!({"A": null, "B": {"C": null, "D": [1, null, {"E": null, "F": 2}]}, "G": "x"});
        let k = |s: &str| NullStep::Key(s.into());
        assert_eq!(
            null_members(&v),
            vec![vec![k("A")], vec![k("B"), k("C")], vec![k("B"), k("D"), NullStep::Index(2), k("E")]]
        );
        let all = null_members(&v);
        let refs: Vec<_> = all.iter().collect();
        assert_eq!(without_members(&v, &refs), serde_json::json!({"B": {"D": [1, null, {"F": 2}]}, "G": "x"}));
    }

    /// Only the `null`s a type refuses go: an `Option` member's `null` and an unmodelled member's stay.
    #[test]
    fn only_refused_nulls_are_removed() {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct S {
            text: String,
            maybe: Option<Vec<i32>>,
            list: Vec<S>,
            #[serde(flatten)]
            other: serde_json::Map<String, serde_json::Value>,
        }
        let value = serde_json::json!({"text": null, "maybe": null, "keep": null,
            "list": [{"text": "a", "maybe": null}, {"text": null, "maybe": [1], "keep2": null}]});
        let mut parses = 0;
        let parsed: S = parse_value(value, &mut |v| {
            parses += 1;
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!(parsed.text, "");
        assert!(parsed.maybe.is_none());
        assert_eq!(parsed.other.get("keep"), Some(&serde_json::Value::Null), "an unmodelled null is kept");
        assert_eq!(parsed.list.len(), 2, "no item removed");
        assert!(parsed.list[0].maybe.is_none() && parsed.list[1].maybe == Some(vec![1]));
        assert_eq!(parsed.list[1].other.get("keep2"), Some(&serde_json::Value::Null));
        assert_eq!(parses, 1 + 2 * 6 + 2, "the strict parse, six nulls each tried alone with and without, the check and the result");
        // A null array item the type refuses is not removed, so the file is refused, not shifted.
        let items = serde_json::json!({"list": [null, {"text": "a"}]});
        assert!(parse_value(items, &mut |v| Ok(serde_json::from_value::<S>(v)?)).is_err());
    }

    /// Json.NET writes `null` for a member with no value and `SettingsBase` reads it back; Rust's plain `String` and
    /// `Vec` members refuse it. The file is read without those `null`s instead of being replaced by the defaults.
    #[test]
    fn a_file_with_nulls_is_read_and_one_without_is_read_exactly() {
        let dir = crate::test_support::temp_dir("nulls");
        let path = dir.join("ApplicationConfig.json");
        std::fs::write(&path, r#"{"ShowTray":false,"CustomScreenshotsPath":null,"HiddenTools":null,"FutureField":null}"#).unwrap();
        let (config, report): (ApplicationConfig, _) = load_reported(&path, None);
        assert_eq!(report.unreadable, None);
        assert!(!config.show_tray, "the values beside the nulls are read");
        assert!(serde_json::from_str::<ApplicationConfig>(&std::fs::read_to_string(&path).unwrap()).is_err(), "the strict read refuses it");
        // Without a refused null, the strict read keeps every value, a null in an unmodelled member too.
        std::fs::write(&path, r#"{"ShowTray":false,"FutureField":null}"#).unwrap();
        let (config, _): (ApplicationConfig, _) = load_reported(&path, None);
        assert_eq!(serde_json::to_value(&config).unwrap()["FutureField"], serde_json::Value::Null);
        assert!(serde_json::to_value(&config).unwrap().as_object().unwrap().contains_key("FutureField"));
    }

    /// A hotkey whose `ImageSettings` is `null` follows the default image settings. A refused `null` beside it (its
    /// `Description`) must not turn that section into one of its own with the default values.
    #[test]
    fn a_null_section_stays_none_beside_a_refused_null() {
        let json = serde_json::json!({"Hotkeys": [{"HotkeyInfo": {"Hotkey": "PrintScreen, Control", "Win": false},
            "TaskSettings": {"Description": null, "Job": "RectangleRegion", "UseDefaultImageSettings": false, "ImageSettings": null}}]});
        assert!(serde_json::from_value::<HotkeysConfig>(json.clone()).is_err(), "the strict read refuses the Description");
        let hotkeys: HotkeysConfig = parse_value(json, &mut |v| Ok(serde_json::from_value(v)?)).unwrap();
        let task = &hotkeys.hotkeys[0].task_settings;
        assert_eq!(task.description, "");
        assert!(task.image_settings.is_none(), "the section still follows the defaults");
        let mut defaults = TaskSettings::default();
        defaults.image_settings.get_or_insert_with(Default::default).image_jpeg_quality = 42;
        assert_eq!(task.resolved(&defaults).image().image_jpeg_quality, 42);
    }

    /// An enum name this version does not know keeps the member's own default, not the enum's first value, and an
    /// item with one is left out of a list (`SettingsBase`'s `Error converting value` handler). A text member that
    /// happens to hold the same name keeps it.
    #[test]
    #[allow(dead_code)]
    fn an_unknown_enum_name_keeps_the_members_default() {
        crate::named_enum! {
            enum Shape { Square, Circle, Star }
        }
        #[derive(serde::Deserialize, Debug)]
        #[serde(default)]
        struct S {
            shape: Shape,
            other_shape: Shape,
            shapes: Vec<Shape>,
            text: String,
            inner: Option<Box<S>>,
        }
        impl Default for S {
            fn default() -> Self {
                S { shape: Shape::Circle, other_shape: Shape::Star, shapes: vec![Shape::Star], text: String::new(), inner: None }
            }
        }
        let json = serde_json::json!({"shape": "Hexagon", "other_shape": "square", "shapes": ["Circle", "Hexagon", "Star"],
            "text": "Hexagon", "inner": {"shape": "Hexagon", "text": null}});
        let plain = serde_json::json!({"shape": "Hexagon"});
        assert_eq!(serde_json::from_value::<S>(plain).unwrap().shape, Shape::Square, "a plain read takes the first value");
        let s: S = parse_value(json, &mut |v| Ok(serde_json::from_value(v)?)).unwrap();
        assert_eq!(s.shape, Shape::Circle);
        assert_eq!(s.other_shape, Shape::Square);
        assert_eq!(s.shapes, [Shape::Circle, Shape::Star]);
        assert_eq!(s.text, "Hexagon");
        let inner = s.inner.unwrap();
        assert_eq!((inner.shape, inner.text.as_str()), (Shape::Circle, ""), "beside a refused null too");
        // A refused null read before the unknown name (keys are read in order) stops the first read before the name.
        let s: S = parse_value(serde_json::json!({"inner": {"text": null}, "shape": "Hexagon"}), &mut |v| {
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!((s.shape, s.other_shape, s.inner.unwrap().text.as_str()), (Shape::Circle, Shape::Star, ""));
        // Without refused nulls, the search is plain reads: the first read, the check without the name, putting it back,
        // and the result.
        let mut parses = 0;
        let s: S = parse_value(serde_json::json!({"shape": "Hexagon", "inner": null}), &mut |v| {
            parses += 1;
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!((s.shape, parses), (Shape::Circle, 4));
        // Different unknown names before and after the refused null.
        let s: S = parse_value(serde_json::json!({"inner": {"text": null}, "other_shape": "Hexagon", "shape": "Pentagon"}), &mut |v| {
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!((s.shape, s.other_shape), (Shape::Circle, Shape::Star));
        let s: S = parse_value(serde_json::json!({"inner": {"other_shape": "Hexagon", "text": null}, "shape": "Pentagon"}), &mut |v| {
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!((s.shape, s.inner.unwrap().other_shape), (Shape::Circle, Shape::Star));

        // A `[Flags]` member with an unknown flag keeps its default too: a hotkey's after capture tasks.
        let json = serde_json::json!({"Hotkeys": [{"TaskSettings": {"Description": "Mine",
            "UseDefaultAfterCaptureJob": false, "AfterCaptureJob": "SaveImageToFile, UploadToTheFuture"}}]});
        let hotkeys: HotkeysConfig = parse_value(json, &mut |v| Ok(serde_json::from_value(v)?)).unwrap();
        let task = &hotkeys.hotkeys[0].task_settings;
        assert_eq!(task.after_capture_job, TaskSettings::default().after_capture_job);
        assert_eq!((task.description.as_str(), task.use_default_after_capture_job), ("Mine", false));
        // The same beside refused nulls read before it.
        let json = serde_json::json!({"Hotkeys": [{"HotkeyInfo": null, "TaskSettings": {"Description": null,
            "UseDefaultAfterCaptureJob": false, "AfterCaptureJob": "SaveImageToFile, UploadToTheFuture"}}]});
        let hotkeys: HotkeysConfig = parse_value(json, &mut |v| Ok(serde_json::from_value(v)?)).unwrap();
        assert_eq!(hotkeys.hotkeys[0].task_settings.after_capture_job, TaskSettings::default().after_capture_job);
    }

    /// Hundreds of refused `null`s cost two parses of the whole file, not one per `null`.
    #[test]
    fn many_refused_nulls_cost_two_whole_parses() {
        let hotkey = serde_json::json!({"HotkeyInfo": {"Hotkey": "PrintScreen, Control", "Win": false},
            "TaskSettings": {"Description": null, "Job": "RectangleRegion", "ImageSettings": null}});
        let json = serde_json::json!({"Hotkeys": vec![hotkey; 500]});
        let size = json.to_string().len();
        let (mut whole, mut small) = (0, 0);
        let hotkeys: HotkeysConfig = parse_value(json, &mut |v| {
            if v.to_string().len() * 10 > size {
                whole += 1;
            } else {
                small += 1;
            }
            Ok(serde_json::from_value(v)?)
        })
        .unwrap();
        assert_eq!(hotkeys.hotkeys.len(), 500);
        assert!(hotkeys.hotkeys.iter().all(|h| h.task_settings.image_settings.is_none()));
        assert_eq!(whole, 3, "the strict parse, the check and the result");
        assert_eq!(small, 2 * 1000);
    }

    #[test]
    fn an_unreadable_file_is_reported_and_an_empty_or_missing_one_is_not() {
        let dir = crate::test_support::temp_dir("unreadable");
        let path = dir.join("HotkeysConfig.json");
        let backup = dir.join("Backup");
        let (_, report): (HotkeysConfig, _) = load_reported(&path, Some(&backup));
        assert_eq!(report.unreadable, None, "missing");
        std::fs::write(&path, "  ").unwrap();
        let (_, report): (HotkeysConfig, _) = load_reported(&path, Some(&backup));
        assert_eq!(report.unreadable, None, "empty");
        std::fs::write(&path, r#"{"Hotkeys": "not a list"}"#).unwrap();
        let (_, report): (HotkeysConfig, _) = load_reported(&path, Some(&backup));
        assert!(report.unreadable.is_some());
        let kept = preserve_unreadable(&path, &backup).unwrap();
        assert!(kept.starts_with(&backup));
        assert!(!kept.file_name().unwrap().to_string_lossy().starts_with("HotkeysConfig-"), "never a weekly backup");
        // Another unreadable content is kept beside the first.
        std::fs::write(&path, r#"{"Hotkeys": 7}"#).unwrap();
        let second = preserve_unreadable(&path, &backup).unwrap();
        assert_ne!(kept, second);
        assert!(kept.exists() && second.exists());
    }

    #[test]
    fn save_and_load_with_backup() {
        let dir = crate::test_support::temp_dir("save-load");
        let path = dir.join("ApplicationConfig.json");
        let backup = dir.join("Backup");
        let mut c = ApplicationConfig::default();
        save_private(&c, &path, Some(&backup)).unwrap();
        c.show_tray = false;
        save_private(&c, &path, Some(&backup)).unwrap();
        let loaded: ApplicationConfig = load(&path, Some(&backup));
        assert!(!loaded.show_tray);
        assert!(backup.join("ApplicationConfig.json").exists());
        std::fs::remove_file(&path).unwrap();
        let fallback: ApplicationConfig = load(&path, Some(&backup));
        assert!(
            fallback.show_tray,
            "falls back to the previous version in Backup"
        );
    }

    /// A Backup folder that cannot be made (here a file is in its place) costs the backups, not the save.
    #[test]
    fn a_failed_backup_does_not_stop_the_save() {
        let dir = crate::test_support::temp_dir("save-no-backup");
        let path = dir.join("ApplicationConfig.json");
        let backup = dir.join("Backup");
        std::fs::write(&backup, b"not a folder").unwrap();
        let mut c = ApplicationConfig::default();
        for show_tray in [false, true] {
            c.show_tray = show_tray;
            save_private(&c, &path, Some(&backup)).unwrap();
            let loaded: ApplicationConfig = load(&path, None);
            assert_eq!(loaded.show_tray, show_tray);
            assert!(!with_suffix(&path, ".temp").exists());
        }
    }

    /// The file that holds the passwords and tokens is readable by its owner only, and so are its backups.
    #[cfg(unix)]
    #[test]
    fn a_private_settings_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        fn mode(path: &std::path::Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        let dir = sharex_test_support::temp_dir("core-private");
        let path = dir.join("UploadersConfig.json");
        let backup = dir.join("Backup");
        let value = serde_json::json!({"MegaPassword": "secret"});
        // A file that another user could read, as the ones this port wrote before.
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        save_private(&value, &path, Some(&backup)).unwrap();
        assert_eq!(mode(&path), 0o600, "the file another user could read");
        assert_eq!(mode(&backup), 0o700, "the backup folder is owner-only");
        // The file it is written through holds the secret as well, and is created with the same mode.
        let temp = dir.join("UploadersConfig.json.temp");
        crate::sys::write_owner_only(&temp, b"{}").unwrap();
        assert_eq!(mode(&temp), 0o600);
        // The backup of the file that was there before.
        let backup_file = backup.join("UploadersConfig.json");
        assert_eq!(mode(&backup_file), 0o600);

        // If an old backup had 0644, saving again replaces its inode rather than streaming secrets into 0644.
        std::fs::set_permissions(&backup_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let old_backup_ino = std::fs::metadata(&backup_file).unwrap().ino();
        save_private(&serde_json::json!({"MegaPassword": "secret2"}), &path, Some(&backup)).unwrap();
        assert_eq!(mode(&backup_file), 0o600);
        assert_ne!(std::fs::metadata(&backup_file).unwrap().ino(), old_backup_ino);

        // The weekly backup.
        let weekly: Vec<_> = std::fs::read_dir(&backup)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("UploadersConfig-"))
            .collect();
        assert_eq!(weekly.len(), 1, "the weekly backup is missing");
        assert_eq!(mode(&weekly[0].path()), 0o600);
    }
}

#[cfg(all(test, unix))]
mod backup_permission_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn an_existing_backup_folder_and_its_old_weekly_backups_are_tightened() {
        let dir = sharex_test_support::temp_path("core-tighten");
        let backup = dir.join("Backup");
        std::fs::create_dir_all(&backup).unwrap();
        set_mode(&backup, 0o755);
        let old = backup.join("UploadersConfig-2026-01-W03.json");
        let other = backup.join("History-2026-01-W03.json");
        let target = dir.join("elsewhere.json");
        for file in [&old, &other, &target] {
            std::fs::write(file, "{}").unwrap();
            set_mode(file, 0o644);
        }
        std::os::unix::fs::symlink(&target, backup.join("UploadersConfig-link.json")).unwrap();

        save_private(&serde_json::json!({}), &dir.join("UploadersConfig.json"), Some(&backup)).unwrap();

        assert_eq!(mode(&backup), 0o700);
        assert_eq!(mode(&old), 0o600);
        assert_eq!(mode(&other), 0o644, "another file's backups are tightened when it is saved");
        assert_eq!(mode(&target), 0o644, "links are not followed");
    }
}

#[cfg(test)]
mod reference_files {
    use super::*;

    /// Round-trips a real ShareX settings file given in `SHAREX_TEST_CONFIG`: every value survives.
    #[test]
    fn real_application_config_round_trips() {
        let Ok(path) = std::env::var("SHAREX_TEST_CONFIG") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        let original: serde_json::Value =
            serde_json::from_str(strip_bom(&text)).unwrap();
        let config: ApplicationConfig =
            serde_json::from_str(strip_bom(&text)).unwrap();
        let written = serde_json::to_value(&config).unwrap();
        let mut diffs = Vec::new();
        diff("", &original, &written, &mut diffs);
        assert!(diffs.is_empty(), "values changed:\n{}", diffs.join("\n"));
    }

    fn diff(path: &str, a: &serde_json::Value, b: &serde_json::Value, out: &mut Vec<String>) {
        use serde_json::Value;
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for (k, v) in x {
                    match y.get(k) {
                        Some(w) => diff(&format!("{path}.{k}"), v, w, out),
                        None => out.push(format!("{path}.{k}: missing")),
                    }
                }
            }
            (Value::Number(x), Value::Number(y)) if x.as_f64() == y.as_f64() => {}
            _ if a != b => out.push(format!("{path}: {a} -> {b}")),
            _ => {}
        }
    }
}
