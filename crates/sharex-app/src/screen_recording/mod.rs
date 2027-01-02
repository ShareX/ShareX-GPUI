//! Screen recording workflow, setup bar, live control bar and region border (`ScreenRecordManager`,
//! `ScreenRecorderBarWindow`, `ScreenRecordWindow`, `RecordingRegionBorder`).

mod bar_tip;
pub mod manager;
pub mod pointer_log;
pub mod record_tray;
pub mod record_window;
pub mod region_border;
pub mod setup_bar;

pub use manager::{abort_recording, pause_resume_recording, start_stop_recording, stop_recording};
pub use region_border::{BorderAccent, RegionOutlineWindow};
