//! The Photo editor window, ported from `legacy/ShareX.PhotoEditor/UI` and `Integration` (PE-02, #122): the window
//! with its title bar, menus and commands, documents and the canvas, the dock and its panels, the toolbar and tool
//! options bar, and the dialogs. It draws the `sharex-photo-editor` core (PE-01) and hosts its tools (PE-03).
//! `sharex-app` opens it ([`show`], [`show_task`]) and supplies what ShareX does with an image
//! ([`PhotoEditorServices`]).

pub mod color_picker;
pub mod commands;
pub mod controls;
pub mod dialogs;
mod file_commands;
mod file_drop;
pub mod display;
pub mod dock;
mod doc_commands;
pub mod dock_view;
pub mod form;
mod history_panel;
mod image_dialogs;
mod edit_dialogs;
mod select_dialogs;
mod layer_style;
mod gradient_editor;
mod clipboard_edits;
mod adjustment_editor;
mod filter_commands;
mod text_editing;
mod settings_dialogs;
mod shortcuts_dialog;
mod toolbar_dialog;
mod preview_session;
mod properties_panel;
mod select_commands;
mod transform_commands;
mod type_commands;
mod layers_panel;
mod panel_commands;
mod side_panels;
mod color_panels;
mod combo_list;
mod doc_items;
mod options_bar;
mod overlay;
mod tool_host;
mod toolbar;
pub mod documents;
pub mod layout;
pub mod ruler;
mod ruler_drag;
pub mod settings;
pub mod text_image;
pub mod thumbnails;
pub mod view;
pub mod wheel;
mod actions;
mod brush_picker;
mod brushes_panel;
mod brush_tip;
mod canvas;
mod canvas_menu;
mod menu_bar;
pub mod menu_keys;
mod start_screen;
mod sys;
mod window;
mod zoom_box;

/// The Photo editor's window chrome, for other windows that use its theme and title bar look: the caption buttons and
/// their glyphs, the light tooltip, menu header access keys, the combo box with its list and what differs between systems.
pub mod chrome {
    pub use crate::combo_list::{combo, Combo};
    pub use crate::menu_bar::{menu_look, text_box_flyout_look};
    pub use crate::sys::{DRAWS_CAPTION_BUTTONS, SYSTEM_BUTTONS_INSET};
    pub use crate::window::{access_text, caption_button, glyph, tooltip, tooltip_style, CLOSE_GLYPH, MAXIMIZE_GLYPH, MINIMIZE_GLYPH, RESTORE_GLYPH};
}

pub use settings::EditorSettings;
pub use window::{save_open_settings, PhotoEditorWindow};

use gpui::{App, Global, RenderImage, WindowHandle};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Does something with an image of the editor (upload, copy, pin, print).
pub type ImageAction = Rc<dyn Fn(image::RgbaImage, &mut App)>;
/// Asks for a screenshot and hands it back, or `None` when it was cancelled.
pub type CaptureRequest = Rc<dyn Fn(Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>, &mut App)>;
/// Called once when a task window closes: the flattened task document, or `None` when it couldn't be produced.
pub type TaskCallback = Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>;

/// `PhotoEditorServices`: the callbacks the host application gives the editor. Each feature that needs one is
/// offered only when it is given (the start screen's screenshot links, for one).
#[derive(Clone, Default)]
pub struct PhotoEditorServices {
    /// The preferences, shortcuts and workspace layout the window opens with; `None` gives the defaults.
    pub settings: Option<EditorSettings>,
    /// Keeps the settings when they change and when the window closes (`Settings.Save`); `None` keeps them in memory
    /// only.
    pub save_settings: Option<Rc<dyn Fn(&EditorSettings, &mut App)>>,
    /// Uploads an image with the host's uploader.
    pub upload_image: Option<ImageAction>,
    /// Copies an image to the clipboard.
    pub copy_image: Option<ImageAction>,
    pub pin_image: Option<ImageAction>,
    pub print_image: Option<ImageAction>,
    /// Runs the host's after capture tasks for the image, with the file it came from.
    pub run_image_task: Option<Rc<dyn Fn(image::RgbaImage, Option<PathBuf>, &mut App)>>,
    /// Lets the user capture a screen region.
    pub capture_region: Option<CaptureRequest>,
    /// Captures the full screen.
    pub capture_fullscreen: Option<CaptureRequest>,
    /// The host's screenshots folder, where the file dialogs start.
    pub default_folder: Option<PathBuf>,
    /// The ShareX icon at a size in device pixels, for the title bar (the C# window loads `ShareXResources.IconBytes`).
    /// Called every frame, so it should keep its images.
    pub title_icon: Option<Rc<dyn Fn(u32) -> Option<Arc<RenderImage>>>>,
    /// The screen the window opens on (`DesktopServices.PlaceOnMainWindowScreen`: the main window's while it is
    /// visible, else the one under the pointer); `None` leaves it to the saved position or the system.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}

/// The one window that `Show` reuses for every document (`PhotoEditorIntegration._window`).
#[derive(Default)]
struct SharedWindow(Option<WindowHandle<PhotoEditorWindow>>);

impl Global for SharedWindow {}

/// `PhotoEditorIntegration.Show`: opens the editor, or brings its window to the front, and opens `files` (those that
/// exist) and `image` (with its document title) in it. The `services` of a window already open stay its own. The task
/// gives the window once it is open (`sharex_ui::when_open`).
pub fn show(services: PhotoEditorServices, files: Vec<PathBuf>, image: Option<(image::RgbaImage, Option<String>)>, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
    let existing = cx.try_global::<SharedWindow>().and_then(|w| w.0);
    let open_documents = move |handle: WindowHandle<PhotoEditorWindow>, cx: &mut App| {
        if files.is_empty() && image.is_none() {
            return;
        }
        let _ = handle.update(cx, |v, window, cx| {
            for path in files {
                v.open_file(&path, window, cx);
            }
            if let Some((image, title)) = image {
                v.open_image(image, title, window, cx);
            }
        });
    };
    if let Some(handle) = existing.filter(|h| h.update(cx, |v, window, cx| v.bring_to_front(window, cx)).is_ok()) {
        open_documents(handle, cx);
        return gpui::Task::ready(Ok(handle.into()));
    }
    // The shared window is kept once it is open, a turn after this: a request in between joins the open that is
    // pending, and brings the window forward and opens its documents in it once it is open (#1623).
    let pending = sharex_ui::single_window::begin_awaiting("photo editor", cx, open_documents, |open_documents, handle: &WindowHandle<PhotoEditorWindow>, cx| {
        let _ = handle.update(cx, |v, window, cx| v.bring_to_front(window, cx));
        open_documents(*handle, cx);
    });
    let (pending, open_documents) = match pending {
        Ok(pending) => pending,
        Err(joined) => return cx.spawn(async move |_| joined.await.map(Into::into)),
    };
    let opening = window::open(services, None, cx);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let result = match &opened {
                Ok(handle) => {
                    cx.default_global::<SharedWindow>().0 = Some(*handle);
                    open_documents(*handle, cx);
                    Ok((*handle).into())
                }
                Err(e) => {
                    log::error!("the Photo editor window could not be opened: {e:#}");
                    Err(anyhow::anyhow!("{e:#}"))
                }
            };
            pending.finish(&opened, cx);
            result
        })
    })
}

/// `PhotoEditorIntegration.ShowTaskDialog`: opens `image` in a Photo editor window of its own, and calls `done` with
/// the edited image once that window closes. The task gives the window once it is open (`sharex_ui::when_open`).
pub fn show_task(services: PhotoEditorServices, image: image::RgbaImage, title: Option<String>, done: TaskCallback, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let done = Rc::new(std::cell::RefCell::new(Some(done)));
    let on_failure = done.clone();
    let opening = window::open(services, Some(done), cx);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok(handle) => {
                let _ = handle.update(cx, |v, window, cx| v.open_task_image(image, title, window, cx));
                Ok(handle.into())
            }
            Err(e) => {
                log::error!("the Photo editor window could not be opened: {e:#}");
                if let Some(done) = on_failure.borrow_mut().take() {
                    done(None, cx);
                }
                Err(e)
            }
        })
    })
}

fn window_closed(handle: WindowHandle<PhotoEditorWindow>, cx: &mut App) {
    if let Some(shared) = cx.try_global::<SharedWindow>()
        && shared.0 == Some(handle)
    {
        cx.set_global(SharedWindow(None));
    }
}

#[cfg(test)]
mod window_tests;
