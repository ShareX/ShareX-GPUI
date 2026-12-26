//! The project file ([`sharex_media::project_file`]).

use crate::model::Project;
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

pub use sharex_media::project_file::Newer;

/// The file extension of a project.
pub const EXTENSION: &str = "sxae";

/// The version this ShareX writes.
const VERSION: u32 = 1;

fn files(project: &mut Project) -> Vec<&mut PathBuf> {
    project.sources.iter_mut().map(|s| &mut s.path).collect()
}

/// Writes `project` to `path`. The old file stays until the new one is whole.
pub fn save(project: &Project, path: &Path) -> Result<()> {
    sharex_media::project_file::save(project, VERSION, files, path)
}

/// Reads the project at `path`. Its files may be missing.
pub fn open(path: &Path) -> Result<Project> {
    let mut project: Project = sharex_media::project_file::open(path, VERSION, files)?;
    if !project.is_valid() {
        bail!("the project is damaged");
    }
    // Numbers are never given out twice, also when the file says otherwise.
    let effects = project.clips().map(|c| &c.effects).chain(project.tracks.iter().map(|t| &t.effects)).chain([&project.effects]).flatten().map(|e| e.id);
    let used = project.sources.iter().map(|s| s.id).chain(project.tracks.iter().map(|t| t.id)).chain(project.clips().map(|c| c.id)).chain(project.markers.iter().map(|m| m.id)).chain(effects);
    project.last_id = used.map(|id| id.0).max().unwrap_or(0).max(project.last_id);
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Id, Source};
    use sharex_media::time::Time;

    #[test]
    fn a_project_reads_back() {
        let folder = sharex_test_support::temp_dir("audio-project");
        let mut p = Project::default();
        let source = p.add_source(Source { id: Id(0), path: folder.join("a.wav"), duration: Time::from_seconds(3.0), channels: 1 });
        let track = p.add_track("Voice".into());
        let mut clip = p.new_clip(source).unwrap();
        (clip.speed, clip.volume) = (1.5, -3.0);
        p.insert(track, clip, Time::from_seconds(1.0));
        p.add_marker(Time::from_seconds(2.0));
        let path = folder.join("a.sxae");
        save(&p, &path).unwrap();
        assert_eq!(open(&path).unwrap(), p);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"a.wav\""));
        for damage in [text.replace("\"speed\": 1.5", "\"speed\": 0"), text.replace("\"rate\": 48000", "\"rate\": 7"), text.replace("\"source\": 1", "\"source\": 9"), text.replace("\"volume\": -3.0", "\"volume\": 999")] {
            assert_ne!(damage, text);
            std::fs::write(&path, damage).unwrap();
            assert!(open(&path).is_err());
        }
    }

    #[test]
    fn a_new_number_is_not_one_of_an_effect() {
        let path = sharex_test_support::temp_dir("audio-project-numbers").join("a.sxae");
        let mut p = Project::default();
        let effect = p.add_effect(&crate::edit::Target::Project, crate::effects::Kind::Echo);
        p.last_id = 0;
        save(&p, &path).unwrap();
        assert!(open(&path).unwrap().new_id() > effect);
    }
}
