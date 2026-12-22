//! The Video editor window, on the `sharex-video-editor` core.
//!
//! The window is laid out in five parts: the bar at the top with the project and the export ([`window`]), the media shelf
//! on the left ([`shelf`]), the stage with the picture and its transport in the middle ([`stage`]), the properties of what
//! is selected on the right ([`inspector`], [`properties`]) and the tracks below ([`timeline`]). Every change goes through
//! [`window::VideoEditorWindow::edit`], which undo, the player and the redraw follow from.

mod controls;
mod export_dialog;
mod inspector;
mod layout;
mod properties;
mod shelf;
mod stage;
mod timeline;
mod window;

pub use window::{show, VideoEditorWindow};

use gpui::App;
use std::path::PathBuf;
use std::rc::Rc;

pub type ImportFolder = Rc<dyn Fn(PathBuf, &mut App)>;

/// What the application gives the editor.
#[derive(Clone, Default)]
pub struct VideoEditorServices {
    /// Where the file dialogs start.
    pub default_folder: Option<PathBuf>,
    /// The folder media was last imported from, in any run; the import dialog starts there while it exists.
    pub import_folder: Option<Rc<dyn Fn(&App) -> Option<PathBuf>>>,
    /// Remembers that folder.
    pub save_import_folder: Option<ImportFolder>,
    /// Uploads an exported file.
    pub upload_file: Option<Rc<dyn Fn(PathBuf, &mut App)>>,
    /// Runs when an export is done (the sound ShareX plays).
    pub on_exported: Option<Rc<dyn Fn(&mut App)>>,
    /// Where the recorder keeps the mouse pointer of its videos ([`sharex_video_editor::pointer`]).
    pub pointer_folder: Option<PathBuf>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}
