//! The image list of the Image resizer, converter, thumbnailer, watermark and combiner and the Animated GIF maker: the
//! files and their selection ([`ImageList`]), and the `ListBox` that shows them ([`image_list_box`]) with the Add and
//! Remove buttons above it ([`list_toolbar`]).

use gpui::{
    div, prelude::FluentBuilder, px, App, ClickEvent, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, Modifiers,
    ParentElement, ScrollHandle, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as s, tr, Key};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{combo, dialog, hsla, icon, open_dialog};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Add: asks for image files with a dialog titled `title`, and hands `add` the ones chosen.
pub(crate) fn ask_images<V: 'static>(title: Key, window: &mut Window, cx: &mut Context<V>, add: impl FnOnce(&mut V, Vec<PathBuf>, &mut Window, &mut Context<V>) + 'static) {
    let receiver = open_dialog::prompt_for_paths(open_dialog::OpenOptions::file().file_types(open_dialog::image_all_types()).multiple(true).title(tr(title)), cx);
    cx.spawn_in(window, async move |this, cx| {
        if let Some(paths) = receiver.await {
            let _ = this.update_in(cx, |this, window, cx| add(this, paths, window, cx));
        }
    })
    .detach();
}

/// Browse: asks for the output folder with a dialog titled `title`, starting in `current` when it exists, and hands `set`
/// the one chosen.
pub(crate) fn ask_output_folder<V: 'static>(title: Key, current: &Path, window: &mut Window, cx: &mut Context<V>, set: impl FnOnce(&mut V, PathBuf, &mut Context<V>) + 'static) {
    let options = open_dialog::OpenOptions::folder().start_folder_opt(open_dialog::existing_folder(current)).title(tr(title));
    let receiver = open_dialog::prompt_for_path(options, cx);
    cx.spawn_in(window, async move |this, cx| {
        if let Some(folder) = receiver.await {
            let _ = this.update(cx, |this, cx| set(this, folder, cx));
        }
    })
    .detach();
}

/// The image list and its selection (`Images`, `SelectedImage` and the ListBox's multiple selection).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageList {
    pub images: Vec<PathBuf>,
    /// The selected rows (`SetSelectedImages`).
    pub selected: BTreeSet<usize>,
    /// `SelectedImage`: the row the preview shows.
    pub primary: Option<usize>,
    /// Where a Shift click's range starts.
    anchor: Option<usize>,
    /// The most recently clicked or moved-to row, used as the keyboard cursor.
    active: Option<usize>,
}

impl ImageList {
    /// Adds the files that exist, in order, and leaves the selection as it is (the Image thumbnailer's `AddFiles`).
    /// Returns the added files.
    pub fn append(&mut self, files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        let added: Vec<PathBuf> = files.into_iter().filter(|f| f.is_file()).collect();
        self.images.extend(added.iter().cloned());
        added
    }

    /// `AddFiles`: adds the files that exist, and selects the first image when none is selected. Returns the added
    /// files.
    pub fn add(&mut self, files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        let added = self.append(files);
        if self.primary.is_none() && !self.images.is_empty() {
            self.select_only(0);
        }
        added
    }

    fn select_only(&mut self, index: usize) {
        self.selected = BTreeSet::from([index]);
        self.primary = Some(index);
        self.anchor = Some(index);
        self.active = Some(index);
    }

    /// The active (keyboard cursor) row, when one is selected.
    pub fn active_row(&self) -> Option<usize> {
        let len = self.images.len();
        self.active
            .filter(|&i| i < len && self.selected.contains(&i))
            .or_else(|| self.primary.filter(|&i| i < len && self.selected.contains(&i)))
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
    }

    fn select_to(&mut self, target: usize, current: Option<usize>, extend: bool) {
        if extend && let Some(curr) = current {
            let anchor = self.anchor.filter(|&a| a < self.images.len() && self.selected.contains(&a)).unwrap_or(curr);
            let (from, to) = if anchor <= target { (anchor, target) } else { (target, anchor) };
            self.selected = (from..=to).collect();
            self.anchor = Some(anchor);
            self.active = Some(target);
            self.primary = Some(target);
        } else {
            self.select_only(target);
        }
    }

    /// Moves the selection by `delta` rows (Up is `-1`, Down is `+1`), clamped to the list ends. With `extend`
    /// (Shift), selects the range from the anchor to the moved-to row while keeping the anchor; `primary` follows
    /// the moved-to row.
    pub fn move_selection(&mut self, delta: i64, extend: bool) {
        if self.images.is_empty() {
            return;
        }
        let last = self.images.len() - 1;
        let current = self.active_row();
        let target = match current {
            Some(curr) => (curr as i64).saturating_add(delta).clamp(0, last as i64) as usize,
            None => if delta < 0 { last } else { 0 },
        };
        self.select_to(target, current, extend);
    }

    /// Moves the selection to the first (`last == false`, Home) or last (`last == true`, End) row. With `extend`
    /// (Shift), selects the range from the anchor to that edge while keeping the anchor; `primary` follows it.
    pub fn select_to_edge(&mut self, last: bool, extend: bool) {
        if self.images.is_empty() {
            return;
        }
        let target = if last { self.images.len() - 1 } else { 0 };
        let current = self.active_row();
        self.select_to(target, current, extend);
    }

    /// Selects every row. Resolves `active` independently (keeping it if valid, else `primary`, else the last
    /// selected row, else 0) and keeps `anchor` if it was a valid selected row before the call (else uses `active`);
    /// `primary` becomes row 0 only when it was `None`.
    pub fn select_all(&mut self) {
        if self.images.is_empty() {
            return;
        }
        let len = self.images.len();
        let active = self
            .active
            .filter(|&i| i < len)
            .or_else(|| self.primary.filter(|&i| i < len))
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
            .unwrap_or(0);
        let anchor = self.anchor.filter(|&i| i < len && self.selected.contains(&i)).unwrap_or(active);
        self.active = Some(active);
        self.anchor = Some(anchor);
        self.selected = (0..len).collect();
        if self.primary.is_none() {
            self.primary = Some(0);
        }
    }

    /// A click on a row: alone it selects only that row, with Ctrl (Cmd on macOS) it toggles the row, with Shift it
    /// selects the range from the last clicked row, and with both it adds that range (`SelectionMode="Multiple"`).
    pub fn click(&mut self, index: usize, toggle: bool, range: bool) {
        if index >= self.images.len() {
            return;
        }
        if range && let Some(anchor) = self.anchor {
            let (from, to) = if anchor <= index { (anchor, index) } else { (index, anchor) };
            // With Ctrl as well, the range is added to the selection.
            if !toggle {
                self.selected.clear();
            }
            self.selected.extend(from..=to);
            self.active = Some(index);
            if self.primary.is_none_or(|p| !self.selected.contains(&p)) {
                self.primary = Some(anchor);
            }
        } else if toggle {
            // Avalonia's `SelectionModel`: selecting a row makes it the anchor; deselecting another leaves the anchor,
            // and deselecting the anchor or the active row itself moves it to a row still selected.
            if !self.selected.remove(&index) {
                self.selected.insert(index);
                self.anchor = Some(index);
                self.active = Some(index);
            } else {
                if self.active == Some(index) {
                    self.active = self.selected.last().copied();
                }
                if self.anchor == Some(index) {
                    self.anchor = self.active.or_else(|| self.selected.last().copied());
                }
            }
            if self.primary.is_none_or(|p| !self.selected.contains(&p)) {
                self.primary = self.selected.first().copied();
            }
        } else {
            self.select_only(index);
        }
    }

    /// `CanRemove`.
    pub fn can_remove(&self) -> bool {
        !self.selected.is_empty() || self.primary.is_some()
    }

    /// `Remove`: removes the selected rows (or the selected image), then selects the first image.
    pub fn remove_selected(&mut self) {
        let mut rows = self.selected.clone();
        if rows.is_empty() {
            rows.extend(self.primary);
        }
        let mut index = 0;
        self.images.retain(|_| {
            let keep = !rows.contains(&index);
            index += 1;
            keep
        });
        self.selected.clear();
        self.primary = None;
        self.anchor = None;
        self.active = None;
        if !self.images.is_empty() {
            self.select_only(0);
        }
    }

    /// Clears the selection (`SelectedImage = null`, as the Image combiner does after adding or removing).
    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.primary = None;
        self.anchor = None;
        self.active = None;
    }

    /// Whether the selected image (`primary`) can move by `delta` rows (`CanMoveUp`, `CanMoveDown`).
    pub fn can_move(&self, delta: i64) -> bool {
        self.primary.is_some_and(|i| {
            let target = i as i64 + delta;
            i < self.images.len() && target >= 0 && (target as usize) < self.images.len()
        })
    }

    /// `MoveUp` / `MoveDown`: moves the selected image by `delta` rows (`Images.Move`); it stays the selected row.
    pub fn move_primary(&mut self, delta: i64) -> bool {
        if !self.can_move(delta) {
            return false;
        }
        let Some(from) = self.primary else { return false };
        let to = (from as i64 + delta) as usize;
        let item = self.images.remove(from);
        self.images.insert(to, item);
        self.select_only(to);
        true
    }

    /// `PreviewFilePath`: the selected image, or the first one.
    pub fn preview_file(&self) -> Option<&Path> {
        self.primary.and_then(|i| self.images.get(i)).or(self.images.first()).map(PathBuf::as_path)
    }
}

/// `ImageThumbnailerViewModel_One_image` / `_Image_count` (`ImageCountText`).
pub fn image_count_text(count: usize) -> String {
    let format = if count == 1 { tr(s::ImageThumbnailerViewModel_One_image) } else { tr(s::ImageThumbnailerViewModel_Image_count) };
    format.replace("{0}", &count.to_string())
}

/// The empty image list's hint (`Drop images here or use the Add button`), a `TextBlock` without wrapping in a
/// centred `StackPanel`: centred when it fits, otherwise on one line from the panel's left edge and cut at its right
/// one (German, Japanese), as Avalonia clips it.
pub(crate) fn drop_hint(text: &'static str, p: &Palette) -> gpui::Div {
    div().max_w_full().overflow_hidden().whitespace_nowrap().text_color(hsla(p.text_secondary)).child(text)
}

/// A key an image list handles (`ListBox`): Select All, or a move of the selection by one row or to an end, extending
/// it with Shift.
#[derive(Clone, Copy)]
enum ListKey {
    SelectAll,
    Step(i64, bool),
    Edge(bool, bool),
}

impl ListKey {
    /// The list key `e` is, if any.
    fn of(e: &KeyDownEvent, cx: &App) -> Option<Self> {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if is_select_all_key(key, m, Modifiers::secondary_key(cx)) {
            return Some(Self::SelectAll);
        }
        if !is_nav_modifiers(m) {
            return None;
        }
        match key {
            "up" => Some(Self::Step(-1, m.shift)),
            "down" => Some(Self::Step(1, m.shift)),
            "home" => Some(Self::Edge(false, m.shift)),
            "end" => Some(Self::Edge(true, m.shift)),
            _ => None,
        }
    }

    /// Whether the key moves the keyboard to another row.
    fn moves(self) -> bool {
        !matches!(self, Self::SelectAll)
    }

    fn apply(self, list: &mut ImageList) {
        match self {
            Self::SelectAll => list.select_all(),
            Self::Step(delta, extend) => list.move_selection(delta, extend),
            Self::Edge(last, extend) => list.select_to_edge(last, extend),
        }
    }
}

/// Whether a keystroke is Select All (`Ctrl+A` on Windows/Linux, `Cmd+A` on macOS) with no extra modifiers held.
fn is_select_all_key(key: &str, modifiers: Modifiers, secondary: Modifiers) -> bool {
    key == "a" && modifiers == secondary
}

/// Whether modifiers allow list navigation (`Up`, `Down`, `Home`, `End`, optionally with `Shift`). Ignores
/// `modifiers.function`, which macOS sets on arrow keys and `Fn+Left`/`Fn+Right` (`Home`/`End`).
fn is_nav_modifiers(modifiers: Modifiers) -> bool {
    !modifiers.control && !modifiers.alt && !modifiers.platform
}

/// A window with an image list.
pub(crate) trait ImageListWindow: Sized + 'static {
    /// The id of the list and the one of its rows.
    const IDS: (&'static str, &'static str);
    /// A row's icon size and the space after it, as measured on the reference.
    const ICON: (f32, f32) = (12.0, 12.0);
    /// Whether a row's text is Normal, not the window's SemiBold.
    const NORMAL_TEXT: bool = false;

    fn list(&self) -> &ImageList;
    fn list_mut(&mut self) -> &mut ImageList;
    /// The list's focus and scroll position.
    fn list_handles(&self) -> (&FocusHandle, &ScrollHandle);
    /// The selection changed which file is previewed.
    fn preview_file_changed(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

/// Applies a selection change to a window's image list, telling it when the previewed file changed.
fn update_selection<V: ImageListWindow>(view: &mut V, change: impl FnOnce(&mut ImageList), window: &mut Window, cx: &mut Context<V>) {
    let before = view.list().preview_file().map(Path::to_path_buf);
    change(view.list_mut());
    if view.list().preview_file().map(Path::to_path_buf) != before {
        view.preview_file_changed(window, cx);
    }
    cx.notify();
}

fn on_key_down<V: ImageListWindow>(view: &mut V, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<V>) {
    let Some(key) = ListKey::of(e, cx) else { return };
    let before = view.list().active_row();
    update_selection(view, |list| key.apply(list), window, cx);
    if key.moves() {
        let active = view.list().active_row();
        if let Some(row) = active {
            view.list_handles().1.scroll_to_item(row);
        }
        // `ListBox` moves the focus to the next item with the arrow keys, without the focus adorner (`Focus()`).
        if active != before {
            sharex_ui::focus::moved_without_adorner(window, cx);
        }
    }
    cx.stop_propagation();
}

/// The `ListBox` of a window's images, filling the space it is given, with `hint` ([`drop_hint`]) while it is empty.
pub(crate) fn image_list_box<V: ImageListWindow>(view: &V, hint: gpui::Div, p: &Palette, window: &Window, cx: &mut Context<V>) -> gpui::Div {
    let list = view.list();
    let (focus, scroll) = view.list_handles();
    let (list_id, row_id) = V::IDS;
    let (icon_size, gap) = V::ICON;
    let hover = hsla(p.control_background_hover);
    let focused = sharex_ui::focus::keyboard_focused(focus, window, cx);
    let active = list.active_row();
    // A `ListBox` of the files for screen readers, each named after its path as the C# `ListBoxItem`s are.
    let mut rows = sharex_ui::a11y::list_box(div().id(list_id), list.images.len())
        .map(|d| sharex_ui::focus::list_area(d, focus))
        .track_scroll(scroll)
        .on_key_down(cx.listener(on_key_down))
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col();
    for (index, path) in list.images.iter().enumerate() {
        let selected = list.selected.contains(&index);
        let fg = if selected { p.accent_foreground } else { p.text };
        let name = path.to_string_lossy().into_owned();
        rows = rows.child(
            // `ListBoxItem` (padding 12,9,12,12) with the template's `Margin="4,3"`: the image icon and the path.
            sharex_ui::a11y::OptionA11y::new(name.clone(), index, selected, active == Some(index))
                .apply(div().id((row_id, index)))
                .map(sharex_ui::focus::list_item)
                .relative()
                .flex_none()
                .pl(px(16.0))
                .pr(px(16.0))
                .pt(px(12.0))
                .pb(px(16.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .gap(px(gap))
                .when(selected, |d| d.bg(sharex_ui::accent_gradient(p)))
                .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                .child(icon(i::IMAGE, icon_size, if selected { p.accent_foreground } else { p.text_secondary }).on_accent(selected))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .when(V::NORMAL_TEXT, |d| d.font_weight(FontWeight::NORMAL))
                        .text_color(hsla(fg))
                        .child(name),
                )
                .when(focused && active == Some(index), |d| d.child(combo::focus_ring(p)))
                .on_click(cx.listener(move |view, e: &ClickEvent, window, cx| {
                    // Another item takes the focus from the pointer, without the focus rectangle.
                    if view.list().active_row() != Some(index) {
                        sharex_ui::focus::moved_without_adorner(window, cx);
                    }
                    window.focus(view.list_handles().0, cx);
                    let m = e.modifiers();
                    let (toggle, range) = (m.secondary(cx), m.shift);
                    update_selection(view, |list| list.click(index, toggle, range), window, cx);
                })),
        );
    }
    div()
        .flex_1()
        .min_h_0()
        .relative()
        // Fluent's `ListBox` background, `SystemChromeMediumLowColor` (measured on the reference).
        .bg(hsla(if p.is_dark() { Rgba8::rgb(0x2B2B2B) } else { Rgba8::rgb(0xF2F2F2) }))
        .child(rows.vertical_scroll_bar(scroll, cx))
        .when(list.images.is_empty(), |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(icon(i::DRAG_DROP_UPLOAD, 42.0, p.text_secondary))
                    .child(hint),
            )
        })
        .when(focused && active.is_none(), |d| d.child(combo::focus_ring(p)))
}

/// What a toolbar button of a list does.
type Action<V> = fn(&mut V, &mut Window, &mut Context<V>);

/// The Add button of a list, with the id `id`.
pub(crate) fn add_button<V: 'static>(id: &'static str, label: &'static str, add: Action<V>, p: &Palette, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    sharex_ui::a11y::name(dialog::button_for(id, sharex_ui::controls::ButtonContent::TextBlock, true, p), label)
        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(label, cx)))
        .on_click(cx.listener(move |view, _, window, cx| add(view, window, cx)))
}

/// A square icon `Button` of a list's toolbar.
pub(crate) fn icon_button<V: 'static>(id: &'static str, name: &'static str, key: &'static str, enabled: bool, action: Action<V>, p: &Palette, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, !enabled), name)
        .min_h(px(40.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .child(sharex_ui::fields::icon_only(40.0, 13.0, |size| sharex_ui::controls::button_icon(key, size, false, enabled, p)))
        .when(enabled, |d| d.on_click(cx.listener(move |view, _, window, cx| action(view, window, cx))))
}

/// Add, Remove and the number of images, above the list. `ids` are the buttons' ids.
pub(crate) fn list_toolbar<V: ImageListWindow>(view: &V, ids: (&'static str, &'static str), add: Action<V>, remove: Action<V>, p: &Palette, cx: &mut Context<V>) -> gpui::Div {
    let list = view.list();
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(add_button(ids.0, tr(s::ImageThumbnailerWindow_Add), add, p, cx))
        .child(icon_button(ids.1, tr(m::AccessibleName_Remove), i::TRASH, list.can_remove(), remove, p, cx))
        .child(div().flex_1().flex().justify_end().text_color(hsla(p.text_secondary)).child(image_count_text(list.images.len())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_files;

    #[test]
    fn adding_keeps_existing_files_and_selects_the_first() {
        let (dir, files) = temp_files(&["a.png", "b.png"]);
        let mut list = ImageList::default();
        let added = list.add(vec![files[0].clone(), dir.join("missing.png"), files[1].clone()]);
        assert_eq!(added, files);
        assert_eq!(list.images, files);
        assert_eq!(list.primary, Some(0));
        assert_eq!(list.selected, BTreeSet::from([0]));
        assert_eq!(list.preview_file(), Some(files[0].as_path()));
        // Adding more keeps the selection.
        list.click(1, false, false);
        list.add(vec![files[0].clone()]);
        assert_eq!(list.primary, Some(1));
        assert_eq!(list.images.len(), 3);
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let (_, files) = temp_files(&["c.png", "d.png", "e.png", "f.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.click(0, true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 2]), Some(2)));
        list.click(2, true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Shift extends from the row last selected (0), not from the one deselected after it (2).
        list.click(1, false, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1]), Some(0)));
        // With Ctrl as well, the range is added.
        list.click(3, true, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3]));
        // A row past the end is ignored.
        list.click(9, false, false);
        assert_eq!(list.selected.len(), 4);
    }

    #[test]
    fn shift_clicks_extend_from_the_row_last_selected() {
        let (_, files) = temp_files(&["c.png", "d.png", "e.png", "f.png"]);
        let mut list = ImageList::default();
        list.append(files.clone());
        // Shift with no earlier click selects just the row.
        list.click(1, false, true);
        assert_eq!(list.selected, BTreeSet::from([1]));
        list.click(2, false, false);
        assert_eq!(list.selected, BTreeSet::from([2]));
        list.click(0, true, false);
        assert_eq!(list.selected, BTreeSet::from([0, 2]));
        list.click(2, true, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        // Shift selects the range from the anchor: the last row selected (0), not the row just deselected.
        list.click(3, false, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3]));
        list.click(2, false, false);
        list.click(3, false, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        list.click(0, false, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        // Ctrl+Shift adds the range from the last clicked row to what is selected.
        list.click(0, false, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        list.click(3, false, false);
        list.click(1, true, false);
        list.click(0, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 3]));
        // A Ctrl click that deselects a row leaves the anchor where the last selected row put it (3).
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(1, true, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        // A row past the end is ignored.
        list.click(9, false, false);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
    }

    #[test]
    fn removing_drops_the_selected_rows_and_selects_the_first() {
        let (_, files) = temp_files(&["g.png", "h.png", "i.png"]);
        let mut list = ImageList::default();
        assert!(!list.can_remove());
        list.add(files.clone());
        assert!(list.can_remove());
        list.click(0, false, false);
        list.click(2, true, false);
        list.remove_selected();
        assert_eq!(list.images, vec![files[1].clone()]);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.remove_selected();
        assert!(list.images.is_empty());
        assert_eq!(list.primary, None);
        assert!(!list.can_remove());
        assert_eq!(list.preview_file(), None);
    }

    #[test]
    fn image_count_text_uses_singular_for_one() {
        assert_eq!(image_count_text(1), "1 image");
        assert_eq!(image_count_text(3), "3 images");
        assert_eq!(image_count_text(0), "0 images");
    }

    #[test]
    fn keyboard_moves_and_clamps_at_both_ends() {
        let (_, files) = temp_files(&["k1.png", "k2.png", "k3.png", "k4.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Up at the top stays clamped at 0.
        list.move_selection(-1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Down steps through rows and clamps at the end.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1]), Some(1)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        // Out-of-range deltas clamp without panicking.
        list.move_selection(i64::MIN, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.move_selection(i64::MAX, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        // With nothing selected, Down selects the first row and Up selects the last row.
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.click(0, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.move_selection(-1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
    }

    #[test]
    fn keyboard_shift_extends_and_shrinks_from_anchor() {
        let (_, files) = temp_files(&["s1.png", "s2.png", "s3.png", "s4.png", "s5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        // Shift+Down extends from anchor 2 and moves primary along with it.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Clamped at the end.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Shift+Up shrinks back toward anchor 2, then extends above it.
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1, 2]), Some(1)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        // Shift+Down shrinks the upward range back toward anchor 2.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1, 2]), Some(1)));
        // Plain Down collapses selection to the row after primary (1 -> 2) and updates the anchor.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
    }

    #[test]
    fn keyboard_home_end_and_select_all() {
        let (_, files) = temp_files(&["e1.png", "e2.png", "e3.png", "e4.png", "e5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        // Shift+End selects from anchor 2 to the last row and moves primary to 4.
        list.select_to_edge(true, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Shift+Home keeps anchor 2 and flips the range to 0..=2 with primary at 0.
        list.select_to_edge(false, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        // Plain End and Home select a single row and move primary and anchor.
        list.select_to_edge(true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([4]), Some(4)));
        list.select_to_edge(false, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Ctrl+A selects every row and keeps primary and anchor where they are.
        list.click(2, false, false);
        list.select_all();
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3, 4]));
        assert_eq!(list.primary, Some(2));
        // Anchor stayed at 2: Shift+Down selects 2..=3.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        // Ctrl+A when primary is None sets primary to 0.
        list.click(1, false, false);
        list.click(1, true, false);
        assert_eq!(list.primary, None);
        list.select_all();
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3, 4]));
        assert_eq!(list.primary, Some(0));
    }

    #[test]
    fn keyboard_navigation_on_empty_list_does_nothing() {
        let mut list = ImageList::default();
        list.move_selection(1, false);
        list.move_selection(-1, false);
        list.move_selection(1, true);
        list.move_selection(-1, true);
        list.select_to_edge(false, false);
        list.select_to_edge(true, false);
        list.select_to_edge(false, true);
        list.select_to_edge(true, true);
        list.select_all();
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        assert_eq!(list.anchor, None);
        assert_eq!(list.active, None);
    }

    #[test]
    fn keyboard_cursor_follows_shift_and_ctrl_clicks() {
        let (_, files) = temp_files(&["c1.png", "c2.png", "c3.png", "c4.png", "c5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        // Click 1, Shift+click 3 leaves primary at 1, but keyboard cursor moves to 3.
        list.click(1, false, false);
        list.click(3, false, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3]), Some(1), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4), Some(4)));
        // Click 0, Ctrl+click 3 leaves primary at 0, but keyboard cursor moves to 3.
        list.click(0, false, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 3]), Some(0), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([3, 4]), Some(4), Some(4)));
        // Plain Down after Ctrl+click moves from the last clicked row (3 -> 4), not from primary (0).
        list.click(0, false, false);
        list.click(3, true, false);
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([4]), Some(4), Some(4)));
    }

    #[test]
    fn keyboard_select_all_and_ctrl_deselect_keep_anchor_and_active_consistent() {
        let (_, files) = temp_files(&["a1.png", "a2.png", "a3.png", "a4.png", "a5.png"]);
        let mut list = ImageList::default();
        list.append(files.clone());
        // Ctrl+A with nothing ever selected sets anchor and active to 0, so Down moves to 1 (not last row).
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1]), Some(1)));
        // Ctrl+A with nothing ever selected followed by Shift+Down selects {0, 1}.
        let mut list = ImageList::default();
        list.append(files.clone());
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1]), Some(1)));
        // Click 1, Ctrl+click 3, Ctrl+click 3 off -> selected {1}, active 1, anchor 1.
        // Ctrl+A keeps active and anchor on 1: Down goes to 2, Shift+Down selects {1, 2}.
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1]), Some(1)));
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([2]), Some(2)));
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1, 2]), Some(2)));
        // Ctrl+A when both anchor and active are valid and non-zero keeps both.
        list.click(1, false, false);
        list.click(3, false, true);
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4)));
        // Deselecting the last selected row clears anchor and active; Ctrl+A resets both to 0.
        list.click(3, false, false);
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.active_row(), None);
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1]), Some(1)));
    }

    #[test]
    fn keyboard_select_all_preserves_valid_cursor_and_resets_stale_anchor() {
        let (_, files) = temp_files(&["a1.png", "a2.png", "a3.png", "a4.png", "a5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        // Click 1, Ctrl+click 3, Ctrl+click 3 off -> selected {1}, primary 1, active 1, stale anchor 3.
        // Ctrl+A must keep active at 1 and reset only the stale anchor to 1 (not move active to 0).
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1]), Some(1), Some(1)));
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1), Some(1)));
        // Down moves from 1 -> 2.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([2]), Some(2), Some(2)));
        // Repeat the same sequence and test Shift+Down -> {1, 2}.
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2]), Some(2), Some(2)));
        // Ctrl+A when nothing was ever selected sets cursor, anchor and primary to 0.
        let mut empty_sel = ImageList { images: files.clone(), ..Default::default() };
        empty_sel.select_all();
        assert_eq!((empty_sel.selected.clone(), empty_sel.primary, empty_sel.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0), Some(0)));
        empty_sel.move_selection(1, true);
        assert_eq!((empty_sel.selected.clone(), empty_sel.primary, empty_sel.active_row()), (BTreeSet::from([0, 1]), Some(1), Some(1)));
        // Click row 3, Ctrl+click row 3 off, Ctrl+A -> cursor, anchor and primary reset to 0.
        list.click(3, false, false);
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0), Some(0)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1]), Some(1), Some(1)));
        // Ctrl+A when both anchor and active are valid and non-zero keeps both.
        list.click(1, false, false);
        list.click(3, false, true);
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4), Some(4)));
    }

    #[test]
    fn select_all_and_nav_modifier_checks() {
        let ctrl = Modifiers::control();
        let cmd = Modifiers::command();
        // Linux/Windows (secondary = Control).
        assert!(is_select_all_key("a", ctrl, ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::super_key(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::shift(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::alt(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::function(), ctrl));
        assert!(!is_select_all_key("a", Modifiers::super_key(), ctrl));
        assert!(!is_select_all_key("a", Modifiers::none(), ctrl));
        assert!(!is_select_all_key("b", ctrl, ctrl));
        // macOS (secondary = Command/platform).
        assert!(is_select_all_key("a", cmd, cmd));
        assert!(!is_select_all_key("a", cmd | ctrl, cmd));
        assert!(!is_select_all_key("a", cmd | Modifiers::shift(), cmd));
        assert!(!is_select_all_key("a", cmd | Modifiers::function(), cmd));
        assert!(!is_select_all_key("a", ctrl, cmd));
        // Navigation keys allow Shift and macOS's Fn flag, but reject Control, Alt and Cmd/Super.
        assert!(is_nav_modifiers(Modifiers::none()));
        assert!(is_nav_modifiers(Modifiers::shift()));
        assert!(is_nav_modifiers(Modifiers::function()));
        assert!(is_nav_modifiers(Modifiers::function() | Modifiers::shift()));
        assert!(!is_nav_modifiers(ctrl));
        assert!(!is_nav_modifiers(Modifiers::alt()));
        assert!(!is_nav_modifiers(cmd));
        assert!(!is_nav_modifiers(cmd | Modifiers::function()));
        assert!(!is_nav_modifiers(ctrl | Modifiers::shift()));
    }
}
