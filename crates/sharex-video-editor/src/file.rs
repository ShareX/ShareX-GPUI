//! The project file: JSON that names the media files and the background image, relative to itself where they are in its
//! folder or below, so a project folder can be moved or given to someone.

use crate::model::{Backdrop, Project};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The file extension of a project.
pub const EXTENSION: &str = "sxve";

/// The version this ShareX writes. One that reads a newer file could lose what it doesn't know, so it doesn't open it.
const VERSION: u32 = 1;

#[derive(Serialize)]
struct Written<'a> {
    version: u32,
    project: &'a Project,
}

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Deserialize)]
struct Read {
    project: Project,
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

/// The files a project names.
fn files(project: &mut Project) -> impl Iterator<Item = &mut PathBuf> {
    let backdrop = if let Backdrop::Image { path } = &mut project.canvas.backdrop { Some(path) } else { None };
    project.media.iter_mut().map(|m| &mut m.path).chain(backdrop)
}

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

/// Writes `project` to `path`. The old file stays until the new one is whole.
pub fn save(project: &Project, path: &Path) -> Result<()> {
    let mut project = project.clone();
    if let Some(folder) = path.parent() {
        for file in files(&mut project) {
            if let Some(inside) = relative(file, folder) {
                *file = inside;
            }
        }
    }
    let json = serde_json::to_vec_pretty(&Written { version: VERSION, project: &project })?;
    let mut name = path.file_name().context("the file has no name")?.to_os_string();
    name.push(".tmp");
    let temp = path.with_file_name(name);
    std::fs::write(&temp, json).and_then(|()| std::fs::rename(&temp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })?;
    Ok(())
}

/// Reads the project at `path`. Its media files may be missing.
pub fn open(path: &Path) -> Result<Project> {
    let json = std::fs::read(path).with_context(|| format!("{} can't be read", path.display()))?;
    let header: Header = serde_json::from_slice(&json).context("this is not a video project")?;
    if header.version > VERSION {
        return Err(Newer.into());
    }
    let mut project = serde_json::from_slice::<Read>(&json).context("the project is damaged")?.project;
    if let Some(folder) = path.parent() {
        for file in files(&mut project).filter(|f| f.is_relative()) {
            // Only a place below the project's own folder.
            if file.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
                bail!("the project is damaged: {}", file.display());
            }
            // Part by part, with the slashes of this system.
            *file = folder.components().chain(file.components()).collect();
        }
    }
    let canvas = &project.canvas;
    if !project.is_valid() || project.main_track().is_none() || crate::model::Canvas::fit_size(canvas.width, canvas.height) != (canvas.width, canvas.height) {
        bail!("the project is damaged");
    }
    // Numbers are never given out twice, also when the file says otherwise.
    let used = project.media.iter().map(|m| m.id).chain(project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id).chain([t.id])));
    project.last_id = used.map(|id| id.0).max().unwrap_or(0).max(project.last_id);
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Id, Media, MediaKind};
    use crate::time::Time;

    fn folder() -> std::path::PathBuf {
        let f = sharex_test_support::temp_path("video-project");
        std::fs::create_dir_all(f.join("media")).unwrap();
        f
    }

    #[test]
    fn a_file_named_by_way_of_the_folder_above_reads_back() {
        let folder = folder();
        let mut p = Project::default();
        let path = folder.join("..").join("a.mp4");
        p.add_media(Media { id: Id(0), path: path.clone(), kind: MediaKind::Video, width: 10, height: 10, duration: Time::from_seconds(3.0), rate: None, has_audio: true, pointer: None });
        let file = folder.join("project.sxve");
        save(&p, &file).unwrap();
        assert_eq!(open(&file).unwrap().media[0].path, path);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_project_reads_back_also_from_another_folder() {
        let folder = folder();
        let mut p = Project::default();
        let media = |path| Media { id: Id(0), path, kind: MediaKind::Video, width: 10, height: 10, duration: Time::from_seconds(3.0), rate: None, has_audio: true, pointer: None };
        let inside = p.add_media(media(folder.join("media").join("a.mp4")));
        let outside = std::env::temp_dir().join("elsewhere.mp4");
        p.add_media(media(outside.clone()));
        p.canvas.backdrop = Backdrop::Image { path: folder.join("media").join("back.png") };
        let clip = p.new_clip(inside).unwrap();
        p.insert(p.main_track().unwrap(), clip, Time::ZERO);
        let path = folder.join("project.sxve");
        save(&p, &path).unwrap();
        assert_eq!(open(&path).unwrap(), p);
        // The whole folder in another place.
        let moved = folder.with_extension("moved");
        std::fs::rename(&folder, &moved).unwrap();
        let q = open(&moved.join("project.sxve")).unwrap();
        assert_eq!(q.media[0].path, moved.join("media").join("a.mp4"));
        assert_eq!(q.media[1].path, outside);
        assert_eq!(q.canvas.backdrop, Backdrop::Image { path: moved.join("media").join("back.png") });
        let text = std::fs::read_to_string(moved.join("project.sxve")).unwrap();
        assert!(text.contains("\"media/a.mp4\"") && text.contains("\"media/back.png\""), "{text}");

        let path = moved.join("project.sxve");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replacen("\"version\": 1", "\"version\": 99, \"new\": {}", 1)).unwrap();
        assert_eq!(open(&path).unwrap_err().downcast::<Newer>().unwrap(), Newer);
        let number = |name: &str, value: &str| {
            let at = text.rfind(&format!("\"{name}\": ")).unwrap() + name.len() + 4;
            let end = at + text[at..].find([',', '\n']).unwrap();
            format!("{}{value}{}", &text[..at], &text[end..])
        };
        let damages = [
            text.replace("media/a.mp4", "../a.mp4"),
            "{}".into(),
            text.replace("\"width\": 1920", "\"width\": 0"),
            text[..200].into(),
            // Times that would run over, and a number that is given twice.
            number("start", "9223372036854775807"),
            number("length", "9223372036854775807"),
            number("length", "-1"),
            number("duration", "-9223372036854775808"),
            text.replace("\"id\": 3", "\"id\": 2"),
            text.replace("\"kind\": \"visual\"", "\"kind\": \"sound\""),
            text.replace("\"media\": 2", "\"media\": 2, \"speed\": 0.0"),
        ];
        for damage in damages {
            assert_ne!(damage, text);
            std::fs::write(&path, damage).unwrap();
            assert!(open(&path).is_err());
        }
        std::fs::remove_dir_all(&moved).unwrap();
    }
}
