//! Project files: JSON that names the files a project uses, relative to itself where they are in its folder or below, so
//! a project folder can be moved or given to someone.

use anyhow::{bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

/// Gives the files a project names.
pub type Files<P> = for<'a> fn(&'a mut P) -> Vec<&'a mut PathBuf>;

#[derive(Serialize)]
struct Written<'a, P> {
    version: u32,
    project: &'a P,
}

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Deserialize)]
struct Read<P> {
    project: P,
}

/// Why a project file could not be opened: a later ShareX wrote it.
#[derive(Debug, PartialEq, Eq)]
pub struct Newer;

impl std::fmt::Display for Newer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the project was made with a newer version of ShareX")
    }
}

impl std::error::Error for Newer {}

/// A path below `folder` as it is written: relative, with the slashes every system reads. `None` for one that goes back up
/// (`folder/../a.mp4`), which [`open`] would not take.
fn relative(path: &Path, folder: &Path) -> Option<PathBuf> {
    let mut written = OsString::new();
    for part in path.strip_prefix(folder).ok()?.components() {
        if !matches!(part, Component::Normal(_)) {
            return None;
        }
        if !written.is_empty() {
            written.push("/");
        }
        written.push(part);
    }
    Some(written.into())
}

/// Writes `project` to `path` as `version` of its kind of file. The old file stays until the new one is whole.
pub fn save<P: Serialize + Clone>(project: &P, version: u32, files: Files<P>, path: &Path) -> Result<()> {
    let mut project = project.clone();
    if let Some(folder) = path.parent() {
        for file in files(&mut project) {
            if let Some(inside) = relative(file, folder) {
                *file = inside;
            }
        }
    }
    let json = serde_json::to_vec_pretty(&Written { version, project: &project })?;
    let path = &sharex_files::linked(path);
    let mut name = path.file_name().context("the file has no name")?.to_os_string();
    name.push(".tmp");
    let temp = path.with_file_name(name);
    // On the disk before it replaces the old one: a power cut after an unflushed rename leaves an empty file.
    let write = |mut file: std::fs::File| file.write_all(&json).and_then(|()| file.sync_all());
    std::fs::File::create(&temp).and_then(write).and_then(|()| sharex_files::replace(&temp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })?;
    Ok(())
}

/// Reads the project at `path`, whose files may be missing. This ShareX writes `version`: it doesn't open a newer file, as
/// it could lose what it doesn't know. The caller checks what is in the project.
pub fn open<P: DeserializeOwned>(path: &Path, version: u32, files: Files<P>) -> Result<P> {
    let json = std::fs::read(path).with_context(|| format!("{} can't be read", path.display()))?;
    let header: Header = serde_json::from_slice(&json).context("this is not a project")?;
    if header.version > version {
        return Err(Newer.into());
    }
    let mut project = serde_json::from_slice::<Read<P>>(&json).context("the project is damaged")?.project;
    if let Some(folder) = path.parent() {
        for file in files(&mut project).into_iter().filter(|f| f.is_relative()) {
            // Only a place below the project's own folder.
            if file.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
                bail!("the project is damaged: {}", file.display());
            }
            // Part by part, with the slashes of this system.
            *file = folder.components().chain(file.components()).collect();
        }
    }
    Ok(project)
}
