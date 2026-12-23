//! The toolbar customization model (`ToolbarCustomizationDialogViewModel`): the toolbar as a row of item and spacer
//! slots, the palette of spacers and hidden items, and the edits the dialog makes (place, remove, spacer width, reset),
//! with hotkey validation.

use crate::toolbar_items::{normalize_hotkey, Hotkey, LayoutItem, ToolbarLayout, MAX_SPACER_WIDTH};
use sharex_l10n::{image_editor as s, tr};

/// A slot of the toolbar row or the palette.
#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    /// An item, by id.
    Item(String),
    /// A group separator: its extra width and whether its line shows.
    Spacer { width: i32, line: bool },
}

impl Slot {
    pub fn is_spacer(&self) -> bool {
        matches!(self, Slot::Spacer { .. })
    }
}

/// The layout being edited.
#[derive(Clone, Debug)]
pub struct CustomizeModel {
    pub items: Vec<LayoutItem>,
    defaults: Vec<LayoutItem>,
}

impl CustomizeModel {
    /// `layout` is the current toolbar, `defaults` the toolbar after Reset (its order also sorts hidden items).
    pub fn new(layout: &ToolbarLayout, defaults: &ToolbarLayout) -> Self {
        Self { items: layout.items.clone(), defaults: defaults.items.clone() }
    }

    pub fn item(&self, id: &str) -> Option<&LayoutItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn item_mut(&mut self, id: &str) -> Option<&mut LayoutItem> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    fn default_order(&self, id: &str) -> usize {
        self.defaults.iter().position(|d| d.id.eq_ignore_ascii_case(id)).unwrap_or(usize::MAX)
    }

    /// The toolbar row: visible items, with a spacer before each one that begins a group (`RebuildLayout`).
    pub fn toolbar_slots(&self) -> Vec<Slot> {
        let mut out = Vec::new();
        for item in self.items.iter().filter(|i| i.visible) {
            if item.begin_group {
                out.push(Slot::Spacer { width: item.spacer_width, line: item.show_spacer_line });
            }
            out.push(Slot::Item(item.id.clone()));
        }
        out
    }

    /// The palette: a spacer with a line, a blank one, then the hidden items in default order.
    pub fn palette_slots(&self) -> Vec<Slot> {
        let mut hidden: Vec<&LayoutItem> = self.items.iter().filter(|i| !i.visible).collect();
        hidden.sort_by_key(|i| self.default_order(&i.id));
        let mut out = vec![Slot::Spacer { width: 0, line: true }, Slot::Spacer { width: 0, line: false }];
        out.extend(hidden.into_iter().map(|i| Slot::Item(i.id.clone())));
        out
    }

    /// Rebuilds the items from a row of slots (`ApplyLayoutTokens`): spacers become the group of the next item, items
    /// not in the row are hidden after the visible ones, in default order.
    fn apply(&mut self, slots: Vec<Slot>) {
        let mut order: Vec<LayoutItem> = Vec::new();
        let (mut begin, mut width, mut line) = (false, 0, true);
        for slot in slots {
            match slot {
                Slot::Spacer { width: w, line: l } => {
                    width = if begin { width.max(w) } else { w };
                    line = if begin { line || l } else { l };
                    begin = true;
                }
                Slot::Item(id) => {
                    let Some(mut item) = self.item(&id).cloned() else { continue };
                    item.visible = true;
                    item.begin_group = begin;
                    item.spacer_width = if begin { width } else { 0 };
                    item.show_spacer_line = !begin || line;
                    begin = false;
                    order.push(item);
                }
            }
        }
        let mut hidden: Vec<LayoutItem> = self.items.iter().filter(|i| !order.iter().any(|o| o.id == i.id)).cloned().collect();
        hidden.sort_by_key(|i| self.default_order(&i.id));
        for mut item in hidden {
            // Items that must stay on the toolbar cannot be hidden.
            if !item.visibility_editable {
                item.visible = true;
                order.push(item);
                continue;
            }
            item.visible = false;
            item.begin_group = false;
            item.spacer_width = 0;
            item.show_spacer_line = true;
            order.push(item);
        }
        self.items = order;
    }

    /// Puts the item `id` at `index` of the toolbar row, moving it if it is there already (`PlaceItem`).
    pub fn place_item(&mut self, id: &str, index: usize) {
        let mut slots = self.toolbar_slots();
        let mut index = index;
        if let Some(old) = slots.iter().position(|s| *s == Slot::Item(id.to_string())) {
            slots.remove(old);
            if old < index {
                index -= 1;
            }
        }
        slots.insert(index.min(slots.len()), Slot::Item(id.to_string()));
        self.apply(slots);
    }

    /// Puts a spacer at `index`, moving the one at `from` (a toolbar slot) or adding a new one (`PlaceSpacer`). Returns
    /// the id of the item after it, whose group the spacer now is.
    pub fn place_spacer(&mut self, index: usize, from: Option<usize>, line: bool) -> Option<String> {
        let mut slots = self.toolbar_slots();
        let mut index = index;
        let mut spacer = Slot::Spacer { width: 0, line };
        if let Some(f) = from.filter(|&f| f < slots.len() && slots[f].is_spacer()) {
            spacer = slots.remove(f);
            if f < index {
                index -= 1;
            }
        }
        let index = index.min(slots.len());
        slots.insert(index, spacer);
        let next = slots[index + 1..].iter().find_map(|s| match s {
            Slot::Item(id) => Some(id.clone()),
            _ => None,
        });
        self.apply(slots);
        next
    }

    /// Takes the slot at `index` off the toolbar: a spacer goes away, an item is hidden (`RemoveSlot`). The File menu
    /// stays.
    pub fn remove_slot(&mut self, index: usize) {
        let mut slots = self.toolbar_slots();
        if index >= slots.len() {
            return;
        }
        if let Slot::Item(id) = &slots[index]
            && self.item(id).is_some_and(|i| !i.visibility_editable)
        {
            return;
        }
        slots.remove(index);
        self.apply(slots);
    }

    /// Sets the width of the spacer before the item `id` (0 to 96).
    pub fn set_spacer_width(&mut self, id: &str, width: i32) {
        if let Some(item) = self.item_mut(id)
            && item.begin_group
        {
            item.spacer_width = width.clamp(0, MAX_SPACER_WIDTH);
        }
    }

    /// Back to the default toolbar (`Reset`).
    pub fn reset(&mut self) {
        self.items = self.defaults.clone();
    }

    /// The first problem with the hotkeys, or `None` when they can be saved (`RefreshValidation`): one that does not
    /// parse, or one that two items use.
    pub fn validation(&self) -> Option<String> {
        let mut used: Vec<(String, &LayoutItem)> = Vec::new();
        for item in &self.items {
            for hotkey in item.hotkeys() {
                if Hotkey::parse(hotkey).is_none() {
                    return Some(tr(s::ToolbarCustomizationDialogView_InvalidHotkey).replace("{0}", tr(item.name)));
                }
                let normalized = normalize_hotkey(hotkey);
                if let Some((_, other)) = used.iter().find(|(h, other)| h.eq_ignore_ascii_case(&normalized) && other.id != item.id) {
                    return Some(
                        tr(s::ToolbarCustomizationDialogView_DuplicateHotkey)
                            .replace("{0}", tr(item.name))
                            .replace("{1}", tr(other.name))
                            .replace("{2}", &sharex_ui::keys::shortcut_text(&normalized)),
                    );
                }
                used.push((normalized, item));
            }
        }
        None
    }

    /// The layout to save, with the hotkeys normalized (`Ok`).
    pub fn finished(&self) -> ToolbarLayout {
        let mut items = self.items.clone();
        for item in items.iter_mut().filter(|i| i.hotkey_editable) {
            if !item.hotkey.trim().is_empty() {
                item.hotkey = normalize_hotkey(&item.hotkey);
            }
            if !item.secondary_hotkey.trim().is_empty() {
                item.secondary_hotkey = normalize_hotkey(&item.secondary_hotkey);
            }
        }
        ToolbarLayout { items }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> CustomizeModel {
        let layout = ToolbarLayout::editor(&[]);
        CustomizeModel::new(&layout, &layout)
    }

    fn ids(slots: &[Slot]) -> Vec<String> {
        slots
            .iter()
            .map(|s| match s {
                Slot::Item(id) => id.clone(),
                Slot::Spacer { line: true, .. } => "|".into(),
                Slot::Spacer { line: false, .. } => "_".into(),
            })
            .collect()
    }

    #[test]
    fn toolbar_shows_groups_as_spacers() {
        let m = model();
        let slots = ids(&m.toolbar_slots());
        assert_eq!(slots[0], "File");
        assert_eq!(slots[1], "|");
        assert_eq!(slots[2], "Select");
        // Both spacers are offered, and nothing is hidden by default.
        assert_eq!(ids(&m.palette_slots()), vec!["|", "_"]);
    }

    #[test]
    fn removing_and_placing_items() {
        let mut m = model();
        let at = m.toolbar_slots().iter().position(|s| *s == Slot::Item("Rectangle".into())).unwrap();
        m.remove_slot(at);
        assert!(!m.item("Rectangle").unwrap().visible);
        assert_eq!(ids(&m.palette_slots())[2], "Rectangle");
        // Back on the toolbar, right after File.
        m.place_item("Rectangle", 1);
        assert_eq!(ids(&m.toolbar_slots())[1], "Rectangle");
        assert!(m.item("Rectangle").unwrap().visible);
        // The File menu cannot be removed.
        m.remove_slot(0);
        assert_eq!(ids(&m.toolbar_slots())[0], "File");
    }

    #[test]
    fn spacers_group_the_next_item() {
        let mut m = model();
        // A blank spacer before Ellipse.
        let at = m.toolbar_slots().iter().position(|s| *s == Slot::Item("Ellipse".into())).unwrap();
        let next = m.place_spacer(at, None, false);
        assert_eq!(next.as_deref(), Some("Ellipse"));
        let e = m.item("Ellipse").unwrap();
        assert!(e.begin_group && !e.show_spacer_line);
        m.set_spacer_width("Ellipse", 200);
        assert_eq!(m.item("Ellipse").unwrap().spacer_width, MAX_SPACER_WIDTH);
        // Removing the spacer ends the group.
        m.remove_slot(at);
        assert!(!m.item("Ellipse").unwrap().begin_group);
    }

    #[test]
    fn validation_finds_invalid_and_duplicate_hotkeys() {
        let mut m = model();
        assert_eq!(m.validation(), None);
        m.item_mut("Ellipse").unwrap().hotkey = "R".into();
        assert!(m.validation().is_some_and(|v| v.contains("(R)")));
        m.item_mut("Ellipse").unwrap().hotkey = "Bogus+R".into();
        assert!(m.validation().is_some());
        m.reset();
        assert_eq!(m.validation(), None);
    }

    /// #1586: the hotkey a duplicate-hotkey error names is written with the shortcut key of the system; the saved text
    /// stays `Ctrl+`.
    #[test]
    fn the_duplicate_hotkey_error_names_the_shortcut_key_of_the_system() {
        let mut m = model();
        m.item_mut("Rectangle").unwrap().hotkey = "Ctrl+R".into();
        m.item_mut("Ellipse").unwrap().hotkey = "Ctrl+R".into();
        let error = m.validation().expect("two items share the hotkey");
        let key = if cfg!(target_os = "macos") { "Cmd+R" } else { "Ctrl+R" };
        assert!(error.contains(key), "{error}");
        assert_eq!(m.item("Ellipse").unwrap().hotkey, "Ctrl+R");
    }
}
