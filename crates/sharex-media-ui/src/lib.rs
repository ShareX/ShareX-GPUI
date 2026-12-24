//! What the windows of ShareX's video and sound editors have in common, in the Photo editor's look: the small [`controls`],
//! the title and status bars ([`frame`]), the [`menu_bar`], menus and drop-down [`lists`], the project's file
//! ([`documents`]), the export dialog ([`exporting`]), and the part of a [`timeline`] that is shown.

pub mod controls;
pub mod documents;
pub mod exporting;
pub mod frame;
pub mod lists;
pub mod menu_bar;
pub mod timeline;

/// ShareX's icon at a size in pixels.
pub type TitleIcon = std::rc::Rc<dyn Fn(u32) -> Option<std::sync::Arc<gpui::RenderImage>>>;
