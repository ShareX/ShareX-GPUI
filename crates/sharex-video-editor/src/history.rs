//! Undo and redo: whole copies of what is edited, which is small: a project, or the part of a video that is kept.

use crate::model::Project;
use std::sync::Arc;

/// How many steps back are kept.
const STEPS: usize = 300;

/// Something whose changes can be undone.
pub trait Edited: Clone + PartialEq {
    /// Whether nothing in it contradicts itself: no edit may break that.
    fn is_valid(&self) -> bool;
}

impl Edited for Project {
    fn is_valid(&self) -> bool {
        self.is_valid()
    }
}

/// The project, or what else is edited, with the ones before and after it.
#[derive(Clone, Debug)]
pub struct History<T = Project> {
    past: Vec<Arc<T>>,
    present: Arc<T>,
    future: Vec<Arc<T>>,
    open: Option<Open<T>>,
    /// It as it was last saved.
    saved: Arc<T>,
}

/// A change going on (a drag, a slider), whose steps are one step to undo.
#[derive(Clone, Debug)]
struct Open<T> {
    name: String,
    /// What could be redone before it, for a drag that comes back to where it began.
    future: Vec<Arc<T>>,
}

impl History {
    pub fn project(&self) -> &Arc<Project> {
        &self.present
    }
}

impl<T: Edited> History<T> {
    /// `present` as a file has it.
    pub fn new(present: T) -> Self {
        let present = Arc::new(present);
        Self { past: Vec::new(), saved: present.clone(), present, future: Vec::new(), open: None }
    }

    pub fn present(&self) -> &Arc<T> {
        &self.present
    }

    /// Makes `change` a step of its own. Gives what the change gives.
    pub fn edit<R>(&mut self, change: impl FnOnce(&mut T) -> R) -> R {
        self.apply(None, change)
    }

    /// Makes `change` part of the step called `name`, which goes on until [`Self::close`] or another change.
    pub fn edit_open<R>(&mut self, name: &str, change: impl FnOnce(&mut T) -> R) -> R {
        self.apply(Some(name), change)
    }

    fn apply<R>(&mut self, name: Option<&str>, change: impl FnOnce(&mut T) -> R) -> R {
        if !self.is_open(name) {
            self.close();
        }
        let mut next = (*self.present).clone();
        let result = change(&mut next);
        debug_assert!(next.is_valid(), "an edit broke what it changed");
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

    /// What there was before the change `name`, for a drag that starts again from there at every move.
    pub fn before_open(&self, name: &str) -> &Arc<T> {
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
