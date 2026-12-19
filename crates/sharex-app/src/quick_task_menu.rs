//! The Quick task menu (`QuickTaskMenu`): the After capture task "Show quick task menu" opens it at the pointer after a
//! capture. Continue goes on with the capture's own tasks, a preset (`QuickTaskPresets`) replaces its after capture and
//! after upload tasks, and "Edit this menu...", Cancel and Escape drop the capture. A click outside the menu leaves it
//! open ("Only explicit actions may dismiss a pending capture").
//!
//! The menu is in a small popup window of its own, exactly as large as the menu (it casts no shadow, as the C#
//! `ContextMenu` doesn't), so a click beside it goes to whatever is under it, as beside the C# menu's popup.

use crate::state::AppState;
use gpui::{
    div, point, px, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use sharex_core::settings::{QuickTaskInfo, TaskSettings};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::Theme;
use std::cell::RefCell;
use std::rc::Rc;

/// A row of the menu, in the order `ShowMenuCore` adds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Continue,
    /// A preset, by its index in `QuickTaskPresets`.
    Preset(usize),
    Separator,
    Edit,
    Cancel,
}

/// Whether `preset` is an upload entry: it has `UploadImageToHost` or `ShowBeforeUploadWindow`, the two upload
/// tasks `after_capture_menu` leaves out when uploads are hidden (#1537).
pub(crate) fn is_upload_preset(preset: &QuickTaskInfo) -> bool {
    preset.after_capture_tasks.contains(sharex_core::AfterCaptureTasks::UploadImageToHost)
        || preset.after_capture_tasks.contains(sharex_core::AfterCaptureTasks::ShowBeforeUploadWindow)
}

/// The menu's rows: Continue, a separator, the presets (one without after capture tasks is a separator) and a
/// separator after them when there are any, "Edit this menu...", a separator and Cancel.
#[cfg(test)]
pub fn rows(presets: &[QuickTaskInfo]) -> Vec<Row> {
    rows_for(presets, false)
}

/// [`rows`], leaving out upload presets and collapsing any separators they leave stranded when `hide_uploads` is set
/// ([`crate::upload::upload_menus_hidden`], D149).
pub(crate) fn rows_for(presets: &[QuickTaskInfo], hide_uploads: bool) -> Vec<Row> {
    let mut rows = vec![Row::Continue, Row::Separator];
    if !hide_uploads {
        if !presets.is_empty() {
            rows.extend(presets.iter().enumerate().map(|(index, p)| if p.is_valid() { Row::Preset(index) } else { Row::Separator }));
            rows.push(Row::Separator);
        }
    } else {
        let mut preset_rows = Vec::new();
        for (index, preset) in presets.iter().enumerate() {
            if preset.is_valid() {
                if !is_upload_preset(preset) {
                    preset_rows.push(Row::Preset(index));
                }
            } else if preset_rows.last().is_some_and(|r| matches!(r, Row::Preset(_))) {
                preset_rows.push(Row::Separator);
            }
        }
        if preset_rows.last() == Some(&Row::Separator) {
            preset_rows.pop();
        }
        if !preset_rows.is_empty() {
            rows.extend(preset_rows);
            rows.push(Row::Separator);
        }
    }
    rows.extend([Row::Edit, Row::Separator, Row::Cancel]);
    rows
}

/// What a click on a row does to the pending capture (`TaskInfoSelected` in `UploadManager.RunImageTask`): the
/// settings it continues with, or none when it is dropped. A preset replaces the after capture and after upload tasks;
/// the capture then goes on without the menu, and with the After capture window only when the preset has it.
pub fn choose(row: &Row, presets: &[QuickTaskInfo], task: &TaskSettings) -> Option<TaskSettings> {
    match row {
        Row::Continue => Some(task.clone()),
        Row::Preset(index) => presets.get(*index).filter(|p| p.is_valid()).map(|preset| {
            let mut task = task.clone();
            task.after_capture_job = preset.after_capture_tasks;
            task.after_upload_job = preset.after_upload_tasks;
            task
        }),
        Row::Separator | Row::Edit | Row::Cancel => None,
    }
}

/// Where the menu goes, in desktop pixels: its top left corner is where Continue's centre is under the pointer
/// (`popup.HorizontalOffset = -center.X`), slid back inside the work area when it does not fit there
/// (`SlideX | SlideY`). `anchor` is Continue's centre in the menu and `work` the work area (x, y, width, height).
pub fn menu_origin(cursor: (i32, i32), menu: (i32, i32), anchor: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let slide = |at: i32, length: i32, start: i32, extent: i32| at.min(start + extent - length).max(start);
    (slide(cursor.0 - anchor.0, menu.0, work.0, work.2), slide(cursor.1 - anchor.1, menu.1, work.1, work.3))
}

type Continued = Box<dyn FnOnce(TaskSettings, &mut App)>;

/// The capture waiting on the menu; taken by the row that settles it, dropped with the menu otherwise.
type Pending = Rc<RefCell<Option<(TaskSettings, Continued)>>>;

fn entries(presets: &[QuickTaskInfo], hide_uploads: bool, pending: &Pending) -> Vec<FlyoutEntry> {
    rows_for(presets, hide_uploads)
        .into_iter()
        .map(|row| {
            let (label, icon) = match &row {
                Row::Continue => (tr(m::QuickTaskMenu_ShowMenu_Continue).to_string(), i::CIRCLE_PLAY),
                Row::Preset(index) => {
                    let preset = &presets[*index];
                    // `GetAfterCaptureTaskIcon(AfterCaptureTasks.GetFlags().FirstOrDefault())`.
                    let first = sharex_core::AfterCaptureTasks::ALL.iter().map(|(f, _)| *f).find(|f| preset.after_capture_tasks.contains(*f));
                    (preset.label(), first.map_or(i::CIRCLE, crate::menus::after_capture_icon))
                }
                Row::Edit => (tr(m::QuickTaskMenu_ShowMenu_Edit_this_menu___).to_string(), i::EDIT),
                Row::Cancel => (tr(m::QuickTaskMenu_ShowMenu_Cancel).to_string(), i::CLOSE),
                Row::Separator => return FlyoutEntry::Separator,
            };
            let pending = pending.clone();
            let presets = presets.to_vec();
            FlyoutEntry::item(label, icon, move |cx| {
                let Some((task, continued)) = pending.borrow_mut().take() else { return };
                let chosen = choose(&row, &presets, &task);
                let edit = row == Row::Edit;
                // After the menu has closed (`Dispatcher.UIThread.Post(action, DispatcherPriority.Background)`).
                cx.defer(move |cx| {
                    if let Some(task) = chosen {
                        continued(task, cx);
                    } else if edit {
                        edit_menu(cx);
                    }
                });
            })
        })
        .collect()
}

/// "Edit this menu..." (`QuickTaskMenuEditorIntegration.Show`).
fn edit_menu(cx: &mut App) {
    crate::quick_task_menu_editor::open(cx);
}

struct QuickTaskMenuWindow {
    menu: Entity<FlyoutMenu>,
}

impl Render for QuickTaskMenuWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .child(self.menu.clone())
    }
}

/// Shows the menu for a capture whose `task` has "Show quick task menu" on. `continued` runs with the settings the
/// capture goes on with when Continue or a preset is chosen, and never when it is dropped.
pub fn show(task: TaskSettings, continued: impl FnOnce(TaskSettings, &mut App) + 'static, cx: &mut App) {
    let presets = AppState::get(cx).config.quick_task_presets.clone();
    let pending: Pending = Rc::new(RefCell::new(Some((task, Box::new(continued)))));
    let menu = cx.new(|_| {
        FlyoutMenu::new("quick-task-menu", move |cx| entries(&presets, crate::upload::upload_menus_hidden(cx), &pending), |window, _| {
            crate::platform::hide_window_now(window);
            window.remove_window();
        })
        // Bare `new Separator()`s, and `continueItem.Focus()`. The window is exactly the menu, as the C# popup is.
        .plain_separators()
        .in_own_window()
        .focused(0)
    });
    let menu_size = menu.read(cx).size(cx);
    let anchor = {
        let d = &Theme::get(cx).density;
        // Continue's centre in the menu: past the 1px border, the menu padding and the 4px scroller margin.
        point(menu_size.width / 2.0, px(1.0 + d.menu_padding.top + 4.0 + d.menu_item_height / 2.0))
    };
    let place = place(&menu, menu_size, anchor, cx);
    // Centred, `Bounds::centered` keeps it within the main display's usable area, where the menu scrolls.
    let bounds = place.as_ref().map_or_else(|| Bounds::centered(None, menu_size, cx), |p| p.bounds);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        // A popup, except on Linux, where an override-redirect popup never gets the keyboard on X11: Escape and Enter
        // went to the window that had it (the main window's Escape closes ShareX without a tray icon).
        kind: sharex_ui::native::frameless_kind(),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: place.as_ref().and_then(|p| p.display),
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let rect = place.map(|p| p.rect);
    let opened = cx.open_window(options, move |window, cx| {
        // A plain topmost popup, in front and active (`placementWindow.Activate()`), at the exact desktop pixels on
        // Windows; the menu window opens on its monitor, so this does not move it across monitors.
        crate::platform::make_menu_popup(window, true, rect, cx);
        // The same on X11 (nothing elsewhere), as a pinned image is (#1166, #1169): no frame, off the taskbar, on top,
        // moved to its place, which the window manager doesn't take from GPUI, and activated, so the menu takes the
        // keys whether or not the window manager focuses a new window (GPUI's X11 windows ignore `focus`).
        sharex_ui::native::make_frameless(window, true);
        if let Some(rect) = rect
            && sharex_ui::native::wm_places_windows(window)
        {
            crate::platform::set_placed_window_rect(window, rect, cx);
            window.activate_window();
        }
        cx.new(|_| QuickTaskMenuWindow { menu })
    });
    sharex_ui::when_open(opened, cx, |opened, _| {
        if let Err(e) = opened {
            // The capture is dropped, as when the C# menu's window closes without a choice.
            log::error!("opening the Quick task menu failed: {e:#}");
        }
    });
}

/// The menu window's size in device pixels at `scale`: exactly the menu (it casts no shadow). The height is the
/// menu's as GPUI lays it out (`device_height`, each length rounded on its own), so the window neither cuts off the
/// menu's bottom nor leaves a gap under it, and at most the work area's `work_height`, where the menu scrolls; the
/// width, which follows the text, rounds up.
fn window_size(menu: gpui::Size<Pixels>, device_height: f32, scale: f32, work_height: i32) -> (i32, i32) {
    ((f32::from(menu.width) * scale - 1e-3).ceil() as i32, (device_height as i32).min(work_height))
}

/// Where the menu window opens: the menu's logical bounds and display, and its desktop rectangle (x, y, width,
/// height) in device pixels. None where the pointer or the monitors cannot be read (Wayland), where it opens centred.
struct Place {
    bounds: Bounds<Pixels>,
    display: Option<gpui::DisplayId>,
    rect: (i32, i32, i32, i32),
}

/// `anchor` is Continue's centre in the menu; across, it is the middle of the width the menu gets on the pointer's monitor.
fn place(menu: &Entity<FlyoutMenu>, size: gpui::Size<Pixels>, anchor: gpui::Point<Pixels>, cx: &App) -> Option<Place> {
    // Windows reads the pointer in the capture crate, X11 in the UI crate's connection; Wayland has neither.
    let cursor = sharex_capture::cursor_position().or_else(sharex_ui::native::pointer_position)?;
    let screens = crate::actions_toolbar::screens();
    let screen = crate::actions_toolbar::screen_at(&screens, cursor)?;
    let device = |v: Pixels| (f32::from(v) * screen.scale).round() as i32;
    // On X11 the monitor list has no work areas: cut the monitor to the desktop's `_NET_WORKAREA` (no change on
    // Windows, where the screen has its own work area and there is no desktop one).
    let work = crate::platform::work_area_on((screen.work.x, screen.work.y, screen.work.width, screen.work.height), sharex_ui::native::work_area());
    // As wide as the menu lays out on that monitor, whatever the scale of the window that rendered last.
    let size = gpui::size(menu.read(cx).size_at(screen.scale, cx).width, size.height);
    // The window's own size places it, so it slides into the work area exactly.
    let (width, height) = window_size(size, menu.read(cx).device_height(screen.scale, cx), screen.scale, work.3);
    let (x, y) = menu_origin(cursor, (width, height), ((width as f32 / 2.0).round() as i32, device(anchor.y)), work);
    let logical = gpui::size(size.width, px(height as f32 / screen.scale));
    let (bounds, display) = crate::actions_toolbar::placement((x, y), logical, cx)?;
    Some(Place { bounds, display, rect: (x, y, width, height) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::{AfterCaptureTasks as C, AfterUploadTasks as U};

    #[test]
    fn the_default_menu_rows() {
        use Row::*;
        let rows = rows(&QuickTaskInfo::default_presets());
        assert_eq!(
            rows,
            vec![
                Continue,
                Separator,
                Preset(0),
                Preset(1),
                Preset(2),
                Preset(3),
                Separator,
                Preset(5),
                Preset(6),
                Preset(7),
                Preset(8),
                Separator,
                Edit,
                Separator,
                Cancel
            ]
        );
    }

    #[test]
    fn without_presets_the_menu_skips_their_separator() {
        assert_eq!(rows(&[]), vec![Row::Continue, Row::Separator, Row::Edit, Row::Separator, Row::Cancel]);
    }

    #[test]
    fn each_row_settles_the_capture_as_the_reference_does() {
        let presets = QuickTaskInfo::default_presets();
        let mut task = TaskSettings::default();
        task.after_capture_job = C::ShowQuickTaskMenu | C::ShowAfterCaptureWindow | C::CopyImageToClipboard;
        task.after_upload_job = U::OpenURL;

        // Continue: the capture's own tasks, the After capture window included.
        assert_eq!(choose(&Row::Continue, &presets, &task), Some(task.clone()));

        // A preset replaces both sets of tasks (so neither the menu nor the After capture window comes back).
        let chosen = choose(&Row::Preset(0), &presets, &task).unwrap();
        assert_eq!(chosen.after_capture_job, C::SaveImageToFile | C::UploadImageToHost);
        assert_eq!(chosen.after_upload_job, U::CopyURLToClipboard);
        assert_eq!(chosen.image_settings, task.image_settings);
        let chosen = choose(&Row::Preset(6), &presets, &task).unwrap();
        assert_eq!((chosen.after_capture_job, chosen.after_upload_job), (C::SaveImageToFile, U::None));

        // Edit this menu, Cancel, a separator and a preset that is gone drop the capture.
        for row in [Row::Edit, Row::Cancel, Row::Separator, Row::Preset(4), Row::Preset(99)] {
            assert_eq!(choose(&row, &presets, &task), None, "{row:?}");
        }
    }

    #[test]
    fn the_menu_opens_with_continue_under_the_pointer_and_slides_into_the_work_area() {
        let work = (0, 0, 1920, 1040);
        // Room everywhere: Continue's centre is on the pointer.
        assert_eq!(menu_origin((800, 500), (300, 500), (150, 21), work), (650, 479));
        // Near the top left corner, the menu slides right and down.
        assert_eq!(menu_origin((10, 5), (300, 500), (150, 21), work), (0, 0));
        // Near the bottom right corner, it slides left and up to stay inside.
        assert_eq!(menu_origin((1915, 1030), (300, 500), (150, 21), work), (1620, 540));
        // A second monitor left of the first, with a taskbar at its top.
        assert_eq!(menu_origin((-1900, 10), (300, 500), (150, 21), (-1920, 40, 1920, 1040)), (-1920, 40));
        // Taller than the work area: from its top.
        assert_eq!(menu_origin((500, 500), (300, 1200), (150, 21), work), (350, 0));
        // X11: the monitor cut to the desktop's `_NET_WORKAREA` (a 40px panel at the top, 25px at the bottom), as
        // `place` does there, so the menu stays clear of both panels.
        let x11 = crate::platform::work_area_on((0, 0, 1920, 1080), Some((0, 40, 1920, 1015)));
        assert_eq!(menu_origin((900, 10), (295, 326), (148, 21), x11), (752, 40));
        assert_eq!(menu_origin((900, 1075), (295, 326), (148, 21), x11), (752, 729));
    }

    #[test]
    fn the_window_is_exactly_the_menu() {
        use gpui::size;
        // No room for a shadow: the window is the menu's size, its height as GPUI lays the menu out.
        assert_eq!(window_size(size(px(293.0), px(326.0)), 326.0, 1.0, 1032), (293, 326));
        // At 150% the rounded rows can add up to less than the rounded logical height (489): the window follows them.
        assert_eq!(window_size(size(px(293.0), px(326.0)), 486.0, 1.5, 1032), (440, 486));
        // The width rounds up (366.25 is 367), so the text never runs past the window's edge.
        assert_eq!(window_size(size(px(293.0), px(326.0)), 407.0, 1.25, 1032), (367, 407));
        // Taller than the work area, the window stops at it and the menu scrolls inside.
        assert_eq!(window_size(size(px(293.0), px(900.0)), 1350.0, 1.5, 1000), (440, 1000));
        // A width measured on device pixels stays there: 449 at 175% is 256.57 logical, which comes back as 449.00003.
        assert_eq!(window_size(size(px(449.0 / 1.75), px(326.0)), 571.0, 1.75, 1032).0, 449);
    }

    #[test]
    fn preset_rows_show_the_label_and_the_first_tasks_icon() {
        let presets = QuickTaskInfo::default_presets();
        let pending: Pending = Rc::new(RefCell::new(None));
        let built = entries(&presets, false, &pending);
        let item = |index: usize| match &built[index] {
            FlyoutEntry::Item(item) => (item.label.to_string(), item.icon.clone()),
            FlyoutEntry::Separator => panic!("row {index} is a separator"),
        };
        assert_eq!(built.len(), 15);
        assert!(matches!(built[1], FlyoutEntry::Separator));
        assert!(matches!(built[6], FlyoutEntry::Separator));
        let (label, icon) = item(5);
        // "Annotate, Save, Upload, Copy URL": Annotate image comes first among its tasks.
        assert_eq!(label, "Annotate, Save, Upload, Copy URL");
        assert!(matches!(icon, sharex_ui::flyout::EntryIcon::Key(k) if k == i::IMAGE_EDITOR));
        let (label, icon) = item(2);
        assert_eq!(label, "Save, Upload, Copy URL");
        assert!(matches!(icon, sharex_ui::flyout::EntryIcon::Key(k) if k == i::SAVE));
        assert!(matches!(item(0).1, sharex_ui::flyout::EntryIcon::Key(k) if k == i::CIRCLE_PLAY));
        assert!(matches!(item(14).1, sharex_ui::flyout::EntryIcon::Key(k) if k == i::CLOSE));
    }

    #[test]
    fn hiding_uploads_leaves_out_upload_presets_and_collapses_stranded_separators() {
        use Row::*;
        let presets = QuickTaskInfo::default_presets();
        let hidden = rows_for(&presets, true);
        assert_eq!(
            hidden,
            vec![
                Continue,
                Separator,
                Preset(1),
                Preset(2),
                Separator,
                Preset(6),
                Preset(7),
                Preset(8),
                Separator,
                Edit,
                Separator,
                Cancel,
            ]
        );
        // Preset indices still point at `QuickTaskPresets`.
        let chosen = choose(&Preset(6), &presets, &TaskSettings::default()).unwrap();
        assert_eq!(chosen.after_capture_job, C::SaveImageToFile);

        let upload = QuickTaskInfo::new("Upload", C::UploadImageToHost, U::CopyURLToClipboard);
        let before_upload = QuickTaskInfo::new("Before upload", C::ShowBeforeUploadWindow, U::None);
        let save = QuickTaskInfo::new("Save", C::SaveImageToFile, U::None);
        let copy = QuickTaskInfo::new("Copy", C::CopyImageToClipboard, U::None);
        let sep = QuickTaskInfo::default();

        assert!(is_upload_preset(&upload));
        assert!(is_upload_preset(&before_upload));
        assert!(!is_upload_preset(&save));
        assert!(!is_upload_preset(&sep));

        // Leading, middle, and trailing separators left behind by hidden upload presets collapse cleanly.
        assert_eq!(
            rows_for(&[upload.clone(), sep.clone(), save.clone()], true),
            vec![Continue, Separator, Preset(2), Separator, Edit, Separator, Cancel]
        );
        assert_eq!(
            rows_for(&[save.clone(), sep.clone(), before_upload.clone(), sep.clone(), copy], true),
            vec![Continue, Separator, Preset(0), Separator, Preset(4), Separator, Edit, Separator, Cancel]
        );
        assert_eq!(
            rows_for(&[save, sep.clone(), upload.clone()], true),
            vec![Continue, Separator, Preset(0), Separator, Edit, Separator, Cancel]
        );
        // When every preset is an upload entry, no preset separator remains either.
        assert_eq!(
            rows_for(&[upload, sep, before_upload], true),
            vec![Continue, Separator, Edit, Separator, Cancel]
        );
    }

    #[test]
    fn quick_task_menu_excludes_upload_entries_under_disable_upload_setting_or_policy() {
        for (policy, setting) in [(false, true), (true, false)] {
            crate::upload::with_disable_upload_policy_for_test(policy, || {
                let dir = std::env::temp_dir().join(format!("sharex-quick-task-disable-{policy}-{setting}"));
                let mut state = AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true });
                state.config.disable_upload = setting;
                let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
                gpui::Application::with_platform(platform).run(move |cx| {
                    cx.set_global(state);
                    crate::theme::apply(cx);
                    sharex_l10n::set_language("en");

                    assert!(crate::upload::upload_menus_hidden(cx));
                    let presets = &AppState::get(cx).config.quick_task_presets;
                    let pending: Pending = Rc::new(RefCell::new(None));
                    let labels: Vec<String> = entries(presets, crate::upload::upload_menus_hidden(cx), &pending)
                        .into_iter()
                        .filter_map(|e| match e {
                            FlyoutEntry::Item(i) => Some(i.label.to_string()),
                            FlyoutEntry::Separator => None,
                        })
                        .collect();
                    assert_eq!(
                        labels,
                        vec![
                            "Continue",
                            "Save, Copy image",
                            "Save, Copy image file",
                            "Save",
                            "Copy image",
                            "Annotate",
                            "Edit this menu...",
                            "Cancel",
                        ]
                    );
                });
            });
        }
    }
}
