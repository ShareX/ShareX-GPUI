//! Undo and redo: whole copies of the project, which is small.

use crate::model::Project;
use std::sync::Arc;

/// How many steps back are kept.
const STEPS: usize = 300;

/// The project with the ones before and after it.
#[derive(Clone, Debug)]
pub struct History {
    past: Vec<Arc<Project>>,
    present: Arc<Project>,
    future: Vec<Arc<Project>>,
    open: Option<Open>,
    /// The project as it was last saved.
    saved: Arc<Project>,
}

/// A change going on (a drag, a slider), whose steps are one step to undo.
#[derive(Clone, Debug)]
struct Open {
    name: String,
    /// What could be redone before it, for a drag that comes back to where it began.
    future: Vec<Arc<Project>>,
}

impl History {
    /// `project` as a file has it.
    pub fn new(project: Project) -> Self {
        let present = Arc::new(project);
        Self { past: Vec::new(), saved: present.clone(), present, future: Vec::new(), open: None }
    }

    pub fn project(&self) -> &Arc<Project> {
        &self.present
    }

    /// Makes `change` a step of its own. Gives what the change gives.
    pub fn edit<R>(&mut self, change: impl FnOnce(&mut Project) -> R) -> R {
        self.apply(None, change)
    }

    /// Makes `change` part of the step called `name`, which goes on until [`Self::close`] or another change.
    pub fn edit_open<R>(&mut self, name: &str, change: impl FnOnce(&mut Project) -> R) -> R {
        self.apply(Some(name), change)
    }

    fn apply<R>(&mut self, name: Option<&str>, change: impl FnOnce(&mut Project) -> R) -> R {
        if !self.is_open(name) {
            self.close();
        }
        let mut next = (*self.present).clone();
        let result = change(&mut next);
        debug_assert!(next.is_valid(), "an edit broke the project");
        if next != *self.present {
            let old = std::mem::replace(&mut self.present, Arc::new(next));
            if self.open.is_none() {
                self.past.push(old);
                if self.past.len() > STEPS {
                    self.past.remove(0);
                }
                let future = std::mem::take(&mut self.future);
                self.open = name.map(|name| Open { name: name.to_owned(), future });
            }
        }
        result
    }

    /// Whether the change going on is the one called `name`.
    fn is_open(&self, name: Option<&str>) -> bool {
        name.is_some() && self.open.as_ref().map(|o| o.name.as_str()) == name
    }

    /// The project before the change `name`, for a drag that starts again from there at every move.
    pub fn before_open(&self, name: &str) -> &Arc<Project> {
        if self.is_open(Some(name)) { self.past.last().unwrap_or(&self.present) } else { &self.present }
    }

    /// Ends the change going on: the next one is a step of its own.
    pub fn close(&mut self) {
        // A drag that came back to where it began is no step.
        if let Some(open) = self.open.take()
            && self.past.last() == Some(&self.present)
        {
            self.past.pop();
            self.future = open.future;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.close();
        let Some(back) = self.past.pop() else { return false };
        self.future.push(std::mem::replace(&mut self.present, back));
        true
    }

    pub fn redo(&mut self) -> bool {
        self.close();
        let Some(next) = self.future.pop() else { return false };
        self.past.push(std::mem::replace(&mut self.present, next));
        true
    }

    pub fn is_saved(&self) -> bool {
        Arc::ptr_eq(&self.saved, &self.present) || *self.saved == *self.present
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.present.clone();
    }
}
