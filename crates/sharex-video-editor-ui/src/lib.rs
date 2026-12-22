//! The Video editor window, on the `sharex-video-editor` core.
//!
//! The window has the Photo editor's look ([`chrome`], [`controls`]): the title bar with the menus, the media shelf on the
//! left ([`shelf`]) and a rail with the tools beside it, the stage with the picture and its transport in the middle
//! ([`stage`]), the properties of what is selected on the right ([`inspector`], [`properties`]), the tracks below
//! ([`timeline`]) and the status bar. Every change goes through [`window::VideoEditorWindow::edit`], which undo, the player
//! and the redraw follow from.

mod chrome;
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

pub type TitleIcon = Rc<dyn Fn(u32) -> Option<std::sync::Arc<gpui::RenderImage>>>;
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
    /// ShareX's icon at a size in pixels, for the title bar.
    pub title_icon: Option<TitleIcon>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}
