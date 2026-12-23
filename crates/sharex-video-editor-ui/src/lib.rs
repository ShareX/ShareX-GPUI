//! The windows of the Video editor, the Video trimmer and the Video player, on the `sharex-video-editor` core.
//!
//! They are made of the same parts: a project that plays and its timeline ([`host`], [`timeline`]), the picture with the
//! transport under it ([`viewer`]), the small pictures and sound levels ([`media`]), the export ([`exporting`]) and the
//! frame around them ([`frame`], [`controls`]), in the Photo editor's look. The trimmer and the player show one video
//! ([`single`]).
//!
//! The editor ([`window`]) adds its menus and panels ([`chrome`]): the media shelf on the left ([`shelf`]) and a rail with
//! the tools beside it, the handles on the picture ([`stage`]), the properties of what is selected on the right
//! ([`inspector`], [`properties`]) and the tracks below ([`tracks`]). Every change goes through
//! [`window::VideoEditorWindow::edit`], which undo, the player and the redraw follow from. The trimmer ([`trimmer`]) has one
//! video, and changes only the part of it that is kept. The player ([`playing`]) has no timeline, and can fill the screen.

mod chrome;
mod controls;
mod export_dialog;
mod exporting;
mod frame;
mod host;
mod inspector;
mod layout;
mod media;
mod playing;
mod properties;
mod shelf;
mod single;
mod stage;
mod timeline;
mod tracks;
mod trimmer;
mod viewer;
mod window;

pub use exporting::ExportServices;
pub use playing::{show as show_player, VideoPlayerServices, VideoPlayerWindow};
pub use trimmer::{show as show_trimmer, VideoTrimmerServices, VideoTrimmerWindow};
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
    /// What is done with an exported file.
    pub export: ExportServices,
    /// Where the recorder keeps the mouse pointer of its videos ([`sharex_video_editor::pointer`]).
    pub pointer_folder: Option<PathBuf>,
    /// ShareX's icon at a size in pixels, for the title bar.
    pub title_icon: Option<TitleIcon>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}
