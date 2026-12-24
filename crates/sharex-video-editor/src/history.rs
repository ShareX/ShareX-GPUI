//! Undo and redo of a project, or of the part of a video that is kept ([`sharex_media::history`]).

use crate::model::Project;

pub use sharex_media::history::Edited;

pub type History<T = Project> = sharex_media::history::History<T>;

impl Edited for Project {
    fn is_valid(&self) -> bool {
        self.is_valid()
    }
}
