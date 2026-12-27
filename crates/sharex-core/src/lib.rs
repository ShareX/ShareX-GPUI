//! ShareX application logic without UI (`ShareX` and the non-UI parts of `ShareX.HelpersLib`): settings
//! compatible with ShareX's JSON files, enums, paths, file naming and the task pipeline.

pub mod cleanup;
pub mod clipboard;
#[cfg(any(windows, test))]
mod clipboard_dib;
pub mod clipboard_read;
pub mod debug_log;
pub mod destinations;
pub mod drawing;
pub mod enums;
pub mod external_program;
pub mod files;
pub mod image_effects;
pub mod input_key;
pub mod locale;
pub mod name_parser;
pub mod paths;
#[doc(hidden)]
pub mod serde_enum;
pub mod settings;
pub mod shell;
pub mod sys;
pub mod task_helpers;
#[cfg(test)]
mod test_support;
pub mod text;
pub mod watch_folder;

pub use enums::*;
pub use input_key::{HotkeyInfo, InputKey};
pub use paths::AppPaths;
