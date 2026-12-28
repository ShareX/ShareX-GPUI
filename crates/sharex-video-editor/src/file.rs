//! The project file ([`sharex_media::project_file`]). It names the media files and the background image.

use crate::model::{Backdrop, Project};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

pub use sharex_media::project_file::Newer;

/// The file extension of a project.
pub const EXTENSION: &str = "sxve";

/// The version this ShareX writes.
const VERSION: u32 = 1;

/// The files a project names.
fn files(project: &mut Project) -> Vec<&mut PathBuf> {
    let backdrop = if let Backdrop::Image { path } = &mut project.canvas.backdrop { Some(path) } else { None };
    project.media.iter_mut().map(|m| &mut m.path).chain(backdrop).collect()
}

/// Writes `project` to `path`. The old file stays until the new one is whole.
pub fn save(project: &Project, path: &Path) -> Result<()> {
    sharex_media::project_file::save(project, VERSION, files, path)
}

/// Reads the project at `path`. Its media files may be missing.
pub fn open(path: &Path) -> Result<Project> {
    let mut project: Project = sharex_media::project_file::open(path, VERSION, files)?;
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
            // Sizes that can't be drawn.
            text.replace("\"content\": {", "\"placement\": {\"scale\": -1.0}, \"content\": {"),
            text.replace("\"content\": {", "\"placement\": {\"x\": 1e300}, \"content\": {"),
        ];
        for damage in damages {
            assert_ne!(damage, text);
            std::fs::write(&path, damage).unwrap();
            assert!(open(&path).is_err());
        }
        std::fs::remove_dir_all(&moved).unwrap();
    }
}
