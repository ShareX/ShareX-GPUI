//! The task selection the thumbnail and list views share (`ThumbnailItems` with `IsSelected`, `_selectionOrder` and
//! `_selectionAnchor` in `MainWindow.axaml.cs`), and the presses and keys that change it.

use super::MainWindow;
use crate::state::AppState;
use gpui::{App, Context, Modifiers, MouseButton, MouseMoveEvent, Pixels, Point, Window};
use std::collections::HashSet;
use std::path::PathBuf;

/// The keys that move the selection (`TryMoveListSelection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavKey {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

impl NavKey {
    pub(super) fn from_key(key: &str) -> Option<NavKey> {
        Some(match key {
            "left" => NavKey::Left,
            "right" => NavKey::Right,
            "up" => NavKey::Up,
            "down" => NavKey::Down,
            "home" => NavKey::Home,
            "end" => NavKey::End,
            _ => return None,
        })
    }
}

/// The selected tasks, in the order they were selected (`_selectionOrder`), and the anchor of Shift ranges
/// (`_selectionAnchor`). The last selected task is the focused one.
#[derive(Default, Debug)]
pub(super) struct Selection {
    order: Vec<u64>,
    anchor: Option<u64>,
}

impl Selection {
    pub(super) fn is_selected(&self, id: u64) -> bool {
        self.order.contains(&id)
    }

    /// The selected tasks, in selection order (`GetSelectedItems`).
    pub(super) fn selected(&self) -> &[u64] {
        &self.order
    }

    /// Forgets the tasks that are no longer listed (`OnTaskRemoved`).
    pub(super) fn retain(&mut self, ids: &HashSet<u64>) {
        self.order.retain(|id| ids.contains(id));
        if self.anchor.is_some_and(|a| !ids.contains(&a)) {
            self.anchor = None;
        }
    }

    fn set(&mut self, id: u64, selected: bool) {
        self.order.retain(|&x| x != id);
        if selected {
            self.order.push(id);
        }
    }

    /// `ClearSelection`: the anchor stays.
    fn clear(&mut self) {
        self.order.clear();
    }

    fn select_only(&mut self, id: u64) {
        self.clear();
        self.set(id, true);
        self.anchor = Some(id);
    }

    /// Selects `from` to `to` in display order, keeping what is already selected in its place.
    fn select_range(&mut self, items: &[u64], from: usize, to: usize) {
        let step: isize = if to >= from { 1 } else { -1 };
        let mut i = from as isize;
        loop {
            let id = items[i as usize];
            if !self.is_selected(id) {
                self.order.push(id);
            }
            if i == to as isize {
                break;
            }
            i += step;
        }
    }

    /// A left press on the task at `index` (`OnThumbnailPointerPressed`, which list rows use too): Shift selects from
    /// the anchor (adding to the selection with Ctrl), Ctrl toggles the task, and a plain press selects only it.
    pub(super) fn press(&mut self, items: &[u64], index: usize, ctrl: bool, shift: bool) {
        let Some(&id) = items.get(index) else { return };
        let anchor = self.anchor.and_then(|a| items.iter().position(|&x| x == a));
        match anchor {
            Some(anchor) if shift => {
                if !ctrl {
                    self.clear();
                }
                self.select_range(items, anchor, index);
            }
            _ if ctrl => {
                let selected = self.is_selected(id);
                self.set(id, !selected);
                self.anchor = Some(id);
            }
            _ => self.select_only(id),
        }
    }

    /// A right press on a task keeps the selection when the task is in it, else selects only the task.
    pub(super) fn right_press(&mut self, id: u64) {
        if !self.is_selected(id) {
            self.select_only(id);
        }
    }

    /// A middle press on the thumbnail at `index` (`Panel_MouseDown` in the WinForms `TaskThumbnailView`, which took any
    /// button): Ctrl and Shift select as with a left press, and a plain press keeps a selection that has the task, as
    /// a right press does.
    fn middle_press(&mut self, items: &[u64], index: usize, ctrl: bool, shift: bool) {
        if ctrl || shift {
            self.press(items, index, ctrl, shift);
        } else if let Some(&id) = items.get(index) {
            self.right_press(id);
        }
    }

    /// A press on the empty area clears the selection and the anchor (`OnMainContentPointerPressed`).
    pub(super) fn press_empty(&mut self) {
        self.clear();
        self.anchor = None;
    }

    /// Moves the selection with a key (`TryMoveListSelection`; Up and Down move by one task in both views, Left and
    /// Right only in the thumbnail view, so the list view never passes them); Shift extends it from the anchor.
    /// Returns the index of the newly focused task.
    pub(super) fn move_key(&mut self, items: &[u64], key: NavKey, extend: bool) -> Option<usize> {
        let count = items.len() as isize;
        if count == 0 {
            return None;
        }
        let current = self.order.last().and_then(|f| items.iter().position(|x| x == f)).map_or(-1, |i| i as isize);
        let target = match key {
            NavKey::Up | NavKey::Left => {
                if current < 0 {
                    count - 1
                } else {
                    current - 1
                }
            }
            NavKey::Down | NavKey::Right => current + 1,
            NavKey::Home => 0,
            NavKey::End => count - 1,
        }
        .clamp(0, count - 1) as usize;
        let anchor = self.anchor.and_then(|a| items.iter().position(|&x| x == a));
        match anchor {
            Some(anchor) if extend => {
                self.clear();
                self.select_range(items, anchor, target);
                // Keep the moving end last so the next key press continues from it.
                self.set(items[target], true);
            }
            _ => self.select_only(items[target]),
        }
        Some(target)
    }
}

/// The selection and the pointer and keyboard state around it, which both views share.
#[derive(Default)]
pub(super) struct TaskSelection {
    pub(super) selection: Selection,
    /// Ctrl or Shift was held when the task was pressed, so releasing it runs no click action and a double-click
    /// opens nothing (`_suppressThumbnailClickAction`).
    pub(super) suppress_click: bool,
    /// The previous click ran no action because Ctrl or Shift was held, so a plain click right after it is not the
    /// second click of a double-click that already ran.
    pub(super) last_click_suppressed: bool,
    /// The task the arrow keys moved the focus to, which shows the focus adorner until a pointer press.
    pub(super) keyboard_focus: Option<u64>,
    /// A press on a task with a file, which may become a drag of that file out of the window (`_thumbnailDragStart`).
    pub(super) file_drag: sharex_ui::file_drag::Gesture,
    /// The pressed task's file (`PrepareThumbnailDrag`).
    pub(super) drag_file: Option<PathBuf>,
    /// The pressed task (`_thumbnailDragSource`), which is not a combine target for its own drag.
    pub(super) drag_task: Option<u64>,
}

/// The file a drag of task `id` carries: its file, when it exists (`PrepareThumbnailDrag`). Only the pressed task is
/// dragged, not the whole selection.
fn task_drag_file(id: u64, cx: &App) -> Option<PathBuf> {
    AppState::get(cx).tasks.iter().find(|t| t.id == id)?.file_path.clone().filter(|p| p.is_file())
}

/// Whether the file drag over `window` is the one it started itself, which it does not take (`OnDrop` returns while
/// `_thumbnailDragSource` is set).
pub(super) fn own_file_drag(window: &Window) -> bool {
    sharex_ui::file_drag::source_window() == Some(window.window_handle().window_id())
}

impl MainWindow {
    /// The ids of the tasks the views show, in display order.
    pub(super) fn ordered_ids(&self, cx: &gpui::App) -> Vec<u64> {
        let tasks = &AppState::get(cx).tasks;
        self.shown_indices(cx).into_iter().map(|index| tasks[index].id).collect()
    }

    /// A left press on a card or row (`OnThumbnailPointerPressed`).
    pub(super) fn press_task(&mut self, id: u64, modifiers: &Modifiers, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        // Cmd on macOS, as Ctrl elsewhere.
        let ctrl = modifiers.control || modifiers.platform;
        self.selection.suppress_click = ctrl || modifiers.shift;
        self.selection.keyboard_focus = None;
        self.task_area_right_press = false;
        // The task's place now: a task may have been added since the last frame.
        let ids = self.ordered_ids(cx);
        if let Some(index) = ids.iter().position(|&x| x == id) {
            self.selection.selection.press(&ids, index, ctrl, modifiers.shift);
        }
        self.selection.drag_file = task_drag_file(id, cx);
        self.selection.drag_task = Some(id);
        if self.selection.drag_file.is_some() {
            self.selection.file_drag.press(position);
        } else {
            self.selection.file_drag = Default::default();
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A pointer move anywhere in the window: past the threshold, the pressed task's file is dragged out
    /// (`OnThumbnailPointerMoved`).
    pub(super) fn task_file_drag(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.file_drag.moved(e.position, e.pressed_button == Some(MouseButton::Left), sharex_ui::file_drag::tap_threshold()) {
            // The file may have gone since the press.
            let files = self.selection.drag_file.clone().filter(|f| f.is_file()).into_iter().collect();
            sharex_ui::file_drag::start(window, cx, files);
        }
    }

    /// A right press on a card or row: it keeps a selection that has the task.
    pub(super) fn right_press_task(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selection.keyboard_focus = None;
        // The release opens the task's menu (MW-04), not the one beside the tasks.
        self.task_area_right_press = false;
        self.task_right_press = true;
        self.selection.selection.right_press(id);
        cx.stop_propagation();
        cx.notify();
    }

    /// A middle press on a card: it selects the task and takes the keyboard focus, so the shortcuts work on it at once.
    /// Unlike a left press it runs no click action and drags nothing, and unlike a right press it opens no menu.
    pub(super) fn middle_press_task(&mut self, id: u64, modifiers: &Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selection.keyboard_focus = None;
        // Cmd on macOS, as Ctrl elsewhere.
        let ctrl = modifiers.control || modifiers.platform;
        let ids = self.ordered_ids(cx);
        if let Some(index) = ids.iter().position(|&x| x == id) {
            self.selection.selection.middle_press(&ids, index, ctrl, modifiers.shift);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Moves the selection with `key`, as `TryMoveListSelection` does with the keyboard focus in the task area, and
    /// moves the focus adorner to the task. Returns the task's index in display order.
    pub(super) fn move_selection(&mut self, key: NavKey, extend: bool, cx: &mut Context<Self>) -> Option<usize> {
        let ids = self.ordered_ids(cx);
        let index = self.selection.selection.move_key(&ids, key, extend)?;
        // `FocusTaskItem`: the card or row takes the keyboard focus, which shows its focus adorner.
        self.selection.keyboard_focus = Some(ids[index]);
        cx.stop_propagation();
        cx.notify();
        Some(index)
    }

    /// A screen reader moves the focus to a task (UI Automation's `SetFocus` on a `TaskTile` in the C# app): the
    /// task takes the keyboard focus, and the selection stays.
    pub(super) fn focus_task(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selection.keyboard_focus = Some(id);
        cx.notify();
    }

    /// The handler for a screen reader's request to focus task `id`.
    pub(super) fn focus_task_listener(id: u64, cx: &mut Context<Self>) -> impl FnMut(&mut Window, &mut gpui::App) + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            let _ = this.update(cx, |this, cx| this.focus_task(id, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ctrl_and_shift_presses() {
        let items = [10, 11, 12, 13, 14];
        let mut s = Selection::default();
        s.press(&items, 1, false, false);
        assert_eq!(s.selected(), &[11]);
        // Shift selects from the anchor.
        s.press(&items, 3, false, true);
        assert_eq!(s.selected(), &[11, 12, 13]);
        // Shift backwards from the same anchor replaces the range.
        s.press(&items, 0, false, true);
        assert_eq!(s.selected(), &[11, 10]);
        // Ctrl toggles and moves the anchor.
        s.press(&items, 4, true, false);
        assert_eq!(s.selected(), &[11, 10, 14]);
        s.press(&items, 10, true, false);
        s.press(&items, 0, true, false);
        assert_eq!(s.selected(), &[11, 14]);
        // Ctrl+Shift adds the range from the anchor (now 10) to the existing selection.
        s.press(&items, 2, true, true);
        assert_eq!(s.selected(), &[11, 14, 10, 12]);
        // Shift without an anchor selects only the task.
        s.press_empty();
        assert!(s.selected().is_empty());
        s.press(&items, 2, false, true);
        assert_eq!(s.selected(), &[12]);
    }

    #[test]
    fn right_press_keeps_a_selection_that_has_the_task() {
        let items = [1, 2, 3];
        let mut s = Selection::default();
        s.press(&items, 0, false, false);
        s.press(&items, 2, false, true);
        s.right_press(2);
        assert_eq!(s.selected(), &[1, 2, 3]);
        s.right_press(9);
        assert_eq!(s.selected(), &[9]);
    }

    #[test]
    fn middle_press_selects_like_the_other_buttons() {
        let items = [1, 2, 3, 4];
        let mut s = Selection::default();
        s.middle_press(&items, 1, false, false);
        assert_eq!(s.selected(), &[2]);
        // Another task replaces the selection, and is the anchor of the next range.
        s.middle_press(&items, 0, false, false);
        assert_eq!(s.selected(), &[1]);
        s.middle_press(&items, 2, false, true);
        assert_eq!(s.selected(), &[1, 2, 3]);
        // A plain press on a selected task keeps the selection.
        s.middle_press(&items, 1, false, false);
        assert_eq!(s.selected(), &[1, 2, 3]);
        // Ctrl toggles.
        s.middle_press(&items, 1, true, false);
        assert_eq!(s.selected(), &[1, 3]);
        s.middle_press(&items, 9, false, false);
        assert_eq!(s.selected(), &[1, 3]);
    }

    #[test]
    fn keys_move_and_extend_the_selection() {
        let items = [1, 2, 3, 4];
        let mut s = Selection::default();
        // With nothing selected, Left and Up start from the last task, Right and Down from the first.
        assert_eq!(s.move_key(&items, NavKey::Up, false), Some(3));
        assert_eq!(s.selected(), &[4]);
        s.press_empty();
        assert_eq!(s.move_key(&items, NavKey::Right, false), Some(0));
        assert_eq!(s.move_key(&items, NavKey::Down, false), Some(1));
        assert_eq!(s.move_key(&items, NavKey::Left, false), Some(0));
        assert_eq!(s.move_key(&items, NavKey::Left, false), Some(0));
        assert_eq!(s.move_key(&items, NavKey::End, false), Some(3));
        assert_eq!(s.move_key(&items, NavKey::Down, false), Some(3));
        // Shift extends from the anchor and keeps the moving end last.
        assert_eq!(s.move_key(&items, NavKey::Home, false), Some(0));
        assert_eq!(s.move_key(&items, NavKey::Right, true), Some(1));
        assert_eq!(s.selected(), &[1, 2]);
        assert_eq!(s.move_key(&items, NavKey::Right, true), Some(2));
        assert_eq!(s.selected(), &[1, 2, 3]);
        assert_eq!(s.move_key(&items, NavKey::Left, true), Some(1));
        assert_eq!(s.selected(), &[1, 2]);
        assert_eq!(s.move_key(&[], NavKey::Left, false), None);
    }

    #[test]
    fn retain_drops_removed_tasks_and_the_anchor() {
        let items = [1, 2, 3];
        let mut s = Selection::default();
        s.press(&items, 1, false, false);
        s.press(&items, 2, true, false);
        s.retain(&HashSet::from([1, 2]));
        assert_eq!(s.selected(), &[2]);
        assert_eq!(s.anchor, None);
    }

    #[test]
    fn nav_keys_by_name() {
        assert_eq!(NavKey::from_key("down"), Some(NavKey::Down));
        assert_eq!(NavKey::from_key("home"), Some(NavKey::Home));
        assert_eq!(NavKey::from_key("pageup"), None);
    }

    /// A middle click on a thumbnail selects it without running the click action, and the shortcuts work on it at once,
    /// also with the keyboard focus in the search box before.
    #[gpui::test]
    fn a_middle_click_on_a_thumbnail_takes_the_shortcuts_to_it(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = crate::test_support::temp_dir("middle-click");
        // With its file there, a left click would open the image viewer.
        let file = dir.join("shot.png");
        image::RgbaImage::new(4, 4).save(&file).unwrap();
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let mut state = AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
            state.config.task_view_mode = sharex_core::TaskViewMode::ThumbnailView;
            state.config.auto_check_update = false;
            for id in 1..=3 {
                let (kind, status) = (sharex_uploaders::DataKind::Image, sharex_core::TaskStatus::Completed);
                state.tasks.push(crate::tasks::TaskItem::new(id, "shot.png".into(), Some(file.clone()), kind, status, None));
            }
            cx.set_global(state);
            crate::main_window::open(cx).unwrap();
        });
        cx.run_until_parked();
        let handle = cx.windows()[0].downcast::<MainWindow>().unwrap();
        let mut window = gpui::VisualTestContext::from_window(handle.into(), cx);
        handle.update(&mut window, |this, window, cx| this.focus_search(window, cx)).unwrap();
        window.update(|window, cx| window.draw(cx).clear(cx));
        let card = handle.update(&mut window, |this, _, _| this.combine.cards.borrow()[&2]).unwrap();

        window.simulate_mouse_down(card.center(), MouseButton::Middle, Modifiers::none());
        window.simulate_mouse_up(card.center(), MouseButton::Middle, Modifiers::none());
        let (selected, menu) = handle.update(&mut window, |this, _, _| (this.selection.selection.selected().to_vec(), this.task_area_menu.is_some())).unwrap();
        assert_eq!(selected, [2]);
        assert!(!menu);
        assert_eq!(window.windows().len(), 1, "the click action ran");

        // Delete takes the selected task off the list.
        window.simulate_keystrokes("delete");
        assert_eq!(window.update(|_, cx| AppState::get(cx).tasks.iter().map(|t| t.id).collect::<Vec<_>>()), [1, 3]);
    }
}
