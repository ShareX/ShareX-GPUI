//! Undo history (`Core/History.cs`, `DocumentState.cs`).
//!
//! Each entry is a whole document state that shares unchanged pixels with its neighbours; editing code copies
//! shared pixels before writing ([`crate::Surface::make_mut`]). The operations that read or restore the document
//! are on [`PhotoDocument`], which owns its history, as the C# document does.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use sharex_l10n::photo_editor as s;
use tiny_skia::Pixmap;

use crate::document::{PhotoDocument, format1};
use crate::items::{AlphaChannel, ColorSamplerPoint, CountGroup, CountItem, Guide, NoteItem, SliceItem};
use crate::layer::{Layer, LayerId, RasterContent};
use crate::surface::Mask;
use crate::vector::{NamedPath, VectorPath};

/// A captured document, shared by history entries and snapshots (`DocumentState`).
#[derive(Debug)]
pub struct DocumentState {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) resolution: f32,
    pub(crate) root: Layer,
    pub(crate) active_layer: Option<LayerId>,
    pub(crate) editing_mask: bool,
    pub(crate) selection: Option<Mask>,
    pub(crate) channels: Vec<AlphaChannel>,
    pub(crate) guides: Vec<Guide>,
    pub(crate) notes: Vec<NoteItem>,
    pub(crate) counts: Vec<CountItem>,
    pub(crate) count_groups: Vec<CountGroup>,
    pub(crate) samplers: Vec<ColorSamplerPoint>,
    pub(crate) slices: Vec<SliceItem>,
    pub(crate) paths: Vec<NamedPath>,
    pub(crate) work_path: Option<VectorPath>,
    pub(crate) composite: OnceLock<Pixmap>,
}

impl DocumentState {
    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn root(&self) -> &Layer {
        &self.root
    }

    /// The flattened image of this state, made on first use (`GetComposite`); the history brush and Fade use it.
    pub fn composite(&self) -> &Pixmap {
        self.composite.get_or_init(|| {
            let mut temp = PhotoDocument::with_options(self.width, self.height, self.resolution, false, None);
            temp.restore_state(self);
            crate::compositor::flatten(&temp)
        })
    }

    /// This state's pixels for a layer, or `None` when the layer was not a pixel layer then (`FindRasterLayer`).
    pub fn find_raster_layer(&self, id: LayerId) -> Option<&RasterContent> {
        self.root.descendants().into_iter().find(|l| l.id() == id).and_then(|l| l.as_raster())
    }

    fn for_each_surface(&self, f: &mut dyn FnMut(usize, u64)) {
        self.root.for_each_surface(f);
        for mask in self.selection.iter().chain(self.channels.iter().map(|c| &c.mask)) {
            f(mask.addr(), mask.byte_size());
        }
    }
}

/// Identifies a history entry or snapshot.
pub type EntryId = u64;

/// A history state or snapshot (`HistoryEntry`).
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    id: EntryId,
    pub name: String,
    state: Arc<DocumentState>,
}

impl HistoryEntry {
    fn new(id: EntryId, name: String, state: Arc<DocumentState>) -> Self {
        Self { id, name, state }
    }

    pub fn id(&self) -> EntryId {
        self.id
    }

    pub fn state(&self) -> &Arc<DocumentState> {
        &self.state
    }
}

/// Linear undo history with snapshots (`History`).
#[derive(Debug)]
pub struct History {
    entries: Vec<HistoryEntry>,
    snapshots: Vec<HistoryEntry>,
    index: i32,
    /// The most states kept (`MaxStates`, the Preferences' History states).
    pub max_states: usize,
    /// Memory the history may hold before the oldest states are dropped, so huge images cannot exhaust memory.
    pub memory_budget: u64,
    /// The state the history brush, art history brush and "erase to history" paint from.
    source: Option<EntryId>,
    next_id: EntryId,
    revision: u64,
}

/// The fewest states kept when trimming for memory, so a few undo steps always remain.
const MIN_STATES: usize = 4;

impl History {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            snapshots: Vec::new(),
            index: -1,
            max_states: 50,
            memory_budget: 1_500_000_000,
            source: None,
            next_id: 0,
            revision: 0,
        }
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn snapshots(&self) -> &[HistoryEntry] {
        &self.snapshots
    }

    /// The current entry's index, or -1 before the history is initialized.
    pub fn index(&self) -> i32 {
        self.index
    }

    pub fn can_undo(&self) -> bool {
        self.index > 0
    }

    pub fn can_redo(&self) -> bool {
        self.index < self.entries.len() as i32 - 1
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        usize::try_from(self.index).ok().and_then(|i| self.entries.get(i))
    }

    /// The state before the current one, which Edit > Fade uses (`Previous`).
    pub fn previous(&self) -> Option<&HistoryEntry> {
        if self.index > 0 { self.entries.get(self.index as usize - 1) } else { None }
    }

    /// The entry or snapshot the history brush paints from (`Source`).
    pub fn source(&self) -> Option<&HistoryEntry> {
        let id = self.source?;
        self.entries.iter().chain(self.snapshots.iter()).find(|e| e.id == id)
    }

    /// Sets the history brush source to an entry or snapshot.
    pub fn set_source(&mut self, id: Option<EntryId>) {
        self.source = id;
        self.changed();
    }

    /// Goes up whenever the history changes (`Changed`), so a panel can tell when to refresh.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    fn entry(&mut self, name: String, state: Arc<DocumentState>) -> HistoryEntry {
        self.next_id += 1;
        HistoryEntry::new(self.next_id, name, state)
    }

    /// Discards the oldest state; the history brush then paints from the first snapshot if that was its source.
    fn drop_oldest(&mut self) {
        let oldest = self.entries.remove(0);
        if self.source == Some(oldest.id) {
            self.source = self.snapshots.first().map(|e| e.id);
        }
    }

    /// Renames a snapshot (`HistoryEntry.Name`).
    pub fn rename_snapshot(&mut self, id: EntryId, name: String) {
        if let Some(snapshot) = self.snapshots.iter_mut().find(|s| s.id == id) {
            snapshot.name = name;
            self.changed();
        }
    }

    /// Removes a snapshot (`DeleteSnapshot`); the history brush then paints from the first of those left, else from the
    /// oldest state, if that was its source.
    pub fn delete_snapshot(&mut self, id: EntryId) {
        self.snapshots.retain(|s| s.id != id);
        if self.source == Some(id) {
            self.source = self.snapshots.first().or(self.entries.first()).map(|e| e.id);
        }
        self.changed();
    }

    /// Discards the states after the current one, the redo chain (`DiscardRedo`).
    pub fn discard_redo(&mut self) {
        if !self.can_redo() {
            return;
        }
        let removed: Vec<HistoryEntry> = self.entries.drain(self.index as usize + 1..).collect();
        if self.source.is_some_and(|s| removed.iter().any(|e| e.id == s)) {
            self.source = self.snapshots.first().or(self.current()).map(|e| e.id);
        }
        self.changed();
    }

    /// Discards every state but the current one (Edit > Purge > Histories, `Purge`).
    pub fn purge(&mut self) {
        let Some(current) = self.current().cloned() else { return };
        let removed: HashSet<EntryId> = self.entries.iter().filter(|e| e.id != current.id).map(|e| e.id).collect();
        self.entries = vec![current.clone()];
        self.index = 0;
        if self.source.is_some_and(|s| removed.contains(&s)) {
            self.source = Some(self.snapshots.first().map_or(current.id, |s| s.id));
        }
        self.changed();
    }
}

impl PhotoDocument {
    /// Starts the history with one state, and a snapshot of the document as opened (`History.Initialize`).
    pub fn init_history(&mut self, name: impl Into<String>) {
        let state = Arc::new(self.capture_state());
        let snapshot_name = self.display_name().trim_end_matches('*').to_string();
        let h = &mut self.history;
        h.entries.clear();
        h.snapshots.clear();
        let entry = h.entry(name.into(), state.clone());
        h.entries.push(entry);
        let snapshot = h.entry(snapshot_name, state);
        h.source = Some(snapshot.id);
        h.snapshots.push(snapshot);
        h.index = 0;
        h.changed();
    }

    /// Records the document as a new history state, dropping the redo chain and the oldest states over the limits,
    /// and marks the document changed (`History.Push`, the window's `Commit`).
    pub fn commit(&mut self, name: impl Into<String>) {
        let state = Arc::new(self.capture_state());
        let h = &mut self.history;
        h.discard_redo();
        let entry = h.entry(name.into(), state);
        h.entries.push(entry);
        while h.entries.len() > h.max_states {
            h.drop_oldest();
        }
        // Each state shares unchanged pixels, but edited layers are copied, so large documents grow quickly.
        while self.history.entries.len() > MIN_STATES && self.history_bytes() > self.history.memory_budget {
            self.history.drop_oldest();
        }
        self.history.index = self.history.entries.len() as i32 - 1;
        self.is_dirty = true;
        self.history.changed();
    }

    /// Bytes held by the distinct pixels the history, its snapshots and the live document reference
    /// (`EstimateBytes`).
    fn history_bytes(&self) -> u64 {
        let mut seen = HashSet::new();
        let mut total = 0u64;
        let mut add = |addr: usize, bytes: u64| {
            if seen.insert(addr) {
                total += bytes;
            }
        };
        self.for_each_live_surface(&mut add);
        for entry in self.history.entries.iter().chain(self.history.snapshots.iter()) {
            entry.state.for_each_surface(&mut add);
        }
        total
    }

    pub fn undo(&mut self) {
        if self.history.can_undo() {
            self.jump_to(self.history.index - 1);
        }
    }

    pub fn redo(&mut self) {
        if self.history.can_redo() {
            self.jump_to(self.history.index + 1);
        }
    }

    /// Restores the state at an index (`JumpTo`); out of range does nothing.
    pub fn jump_to(&mut self, index: i32) {
        let Some(state) = usize::try_from(index).ok().and_then(|i| self.history.entries.get(i)).map(|e| e.state.clone()) else {
            return;
        };
        self.history.index = index;
        self.restore_state(&state);
        self.is_dirty = true;
        self.history.changed();
    }

    /// Restores a snapshot and records that as a new state (`RestoreSnapshot`).
    pub fn restore_snapshot(&mut self, id: EntryId) {
        let Some(snapshot) = self.history.snapshots.iter().find(|s| s.id == id).cloned() else { return };
        self.restore_state(&snapshot.state);
        self.commit(snapshot.name);
    }

    /// Adds a snapshot of the current state, named "Snapshot N" unless a name is given (`CreateSnapshot`).
    pub fn create_snapshot(&mut self, name: Option<String>) -> EntryId {
        let name = name.unwrap_or_else(|| format1(sharex_l10n::tr(s::History_SnapshotNumber), self.history.snapshots.len()));
        let state = match self.history.current() {
            Some(current) => current.state.clone(),
            None => Arc::new(self.capture_state()),
        };
        let h = &mut self.history;
        let snapshot = h.entry(name, state);
        let id = snapshot.id;
        h.snapshots.push(snapshot);
        h.changed();
        id
    }

    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deleted_snapshot_gives_the_history_brush_another_source() {
        let mut doc = PhotoDocument::new(4, 4);
        doc.init_history("Open");
        let (first, second) = (doc.history().snapshots()[0].id(), doc.create_snapshot(None));
        let h = doc.history_mut();
        h.rename_snapshot(second, "Named".into());
        assert_eq!(h.snapshots()[1].name, "Named");
        h.set_source(Some(second));
        h.delete_snapshot(second);
        assert_eq!(h.source().map(|e| e.id()), Some(first));
        h.delete_snapshot(first);
        assert!(h.snapshots().is_empty());
        assert_eq!(h.source().map(|e| e.id()), Some(h.entries()[0].id()));
    }
}
