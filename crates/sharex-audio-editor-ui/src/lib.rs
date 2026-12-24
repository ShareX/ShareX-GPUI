//! The Audio editor window, on the `sharex-audio-editor` core.
//!
//! The tracks are the middle of it ([`timeline`]), with their heads on the left ([`heads`]). Over them is a bar with what
//! is done most ([`chrome`]), under them the deck with the clock, the transport, the recording and the meters ([`deck`]),
//! and beside them the properties and effects of what is selected ([`inspector`], [`effects_panel`]). A drag over a waveform selects a part of it, and
//! what the bar does, it does to that; a clip is moved by its name, trimmed by its ends and faded by two handles.
//!
//! Every change goes through [`window::AudioEditorWindow::edit`], which undo, the player and the redraw follow from. The
//! controls, the menus, the export dialog and the project's file are those of the Video editor (`sharex-media-ui`).

mod chrome;
mod deck;
mod effects_panel;
mod export_dialog;
mod heads;
mod inspector;
mod layout;
mod recording;
mod timeline;
mod window;

pub use sharex_media_ui::exporting::ExportServices;
pub use sharex_media_ui::TitleIcon;
pub use window::{show, AudioEditorWindow};

use gpui::App;
use std::path::PathBuf;
use std::rc::Rc;

pub type SaveFolder = Rc<dyn Fn(PathBuf, &mut App)>;

/// What the application gives the editor.
#[derive(Clone, Default)]
pub struct AudioEditorServices {
    /// Where the file dialogs start.
    pub default_folder: Option<PathBuf>,
    /// Where recordings are kept.
    pub recordings_folder: Option<PathBuf>,
    /// The folder files were last added from, in any run; the dialog starts there while it exists.
    pub import_folder: Option<Rc<dyn Fn(&App) -> Option<PathBuf>>>,
    /// Remembers that folder.
    pub save_import_folder: Option<SaveFolder>,
    /// What is done with an exported file.
    pub export: ExportServices,
    /// ShareX's icon at a size in pixels, for the title bar.
    pub title_icon: Option<TitleIcon>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}
