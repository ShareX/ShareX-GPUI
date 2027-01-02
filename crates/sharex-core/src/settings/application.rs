//! `ApplicationConfig.json`.

use super::task::TaskSettings;
use crate::drawing::{DColor, DPoint, DRect, DSize};
use crate::enums::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ApplicationConfig {
    pub default_task_settings: TaskSettings,
    pub show_start_screen: bool,
    pub show_icon_pack_prompt: bool,
    pub file_upload_default_directory: String,
    /// The folder media was last imported from in the Video editor (not in ShareX); empty until then, and
    /// not written.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub video_editor_import_directory: String,
    /// The same for the Audio editor.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audio_editor_import_directory: String,
    pub name_parser_auto_increment_number: i64,
    pub first_time_minimize_to_tray: bool,
    pub screenshot_delay_just_once: bool,

    // General
    pub language: SupportedLanguage,
    pub show_tray: bool,
    pub silent_run: bool,
    pub tray_icon_progress_enabled: bool,
    pub taskbar_progress_enabled: bool,
    pub use_white_share_x_icon: bool,
    pub remember_main_form_position: bool,
    pub main_form_position: DPoint,
    pub remember_main_form_size: bool,
    pub main_form_size: DSize,
    pub tray_left_click_action: HotkeyType,
    pub tray_left_double_click_action: HotkeyType,
    pub tray_middle_click_action: HotkeyType,
    pub auto_check_update: bool,
    pub update_channel: UpdateChannel,

    pub theme_options: ThemeOptions,

    // Paths
    pub use_custom_screenshots_path: bool,
    pub custom_screenshots_path: String,
    pub save_image_sub_folder_pattern: String,
    pub save_image_sub_folder_pattern_window: String,

    // Main window
    pub task_view_mode: TaskViewMode,
    /// Whether the bar with the search, filters and view buttons shows above the tasks (not in ShareX, D282).
    pub show_task_bar: bool,
    pub show_columns: bool,
    pub task_list_view_column_widths: Vec<i32>,
    pub image_preview: ImagePreviewVisibility,
    pub image_preview_location: ImagePreviewLocation,
    pub image_preview_width: i32,
    pub image_preview_height: i32,
    pub show_thumbnail_title: bool,
    pub thumbnail_title_location: ThumbnailTitleLocation,
    pub thumbnail_size: DSize,
    pub thumbnail_click_action: ThumbnailViewClickAction,
    pub hidden_tools: Vec<String>,
    /// Recently used colors, newest first, shared by the color pickers (`HelpersOptions.RecentColors`).
    pub recent_colors: Vec<DColor>,

    // Clipboard formats
    /// Custom formats under the main window's Copy submenu (`ClipboardContentFormats`, empty by default).
    #[serde(deserialize_with = "super::task::null_as_default")]
    pub clipboard_content_formats: Vec<ClipboardFormat>,

    // Upload
    pub upload_limit: i32,
    pub buffer_size_power: i32,
    pub max_upload_fail_retry: i32,

    // History
    pub history_save_tasks: bool,
    #[serde(rename = "HistoryCheckURL")]
    pub history_check_url: bool,
    #[serde(rename = "HistorySaveOCRText")]
    pub history_save_ocr_text: bool,
    pub history_settings: super::history::HistorySettings,
    pub image_history_settings: super::history::ImageHistorySettings,
    pub recent_tasks_save: bool,
    pub recent_tasks_max_count: i32,
    pub recent_tasks_show_in_main_window: bool,
    pub recent_tasks_show_in_tray_menu: bool,
    pub recent_tasks_tray_menu_most_recent_first: bool,
    /// Whether the main window keeps only the last `task_list_limit` finished tasks (ShareX/ShareX#9209).
    pub task_list_limit_enabled: bool,
    pub task_list_limit: i32,

    // Advanced
    pub binary_units: bool,
    /// Whether the main window lists the newest task first (not in ShareX, whose `ShowMostRecentTaskFirst` does nothing and
    /// is off in every file it saved).
    pub show_newest_task_first: bool,
    pub workflows_only_show_edited: bool,
    pub tray_auto_expand_capture_menu: bool,
    /// ShareX leaves it `null` until it is set (no initializer in `ApplicationConfig.cs`).
    #[serde(deserialize_with = "super::task::null_as_default")]
    pub browser_path: Option<String>,
    pub save_settings_after_task_completed: bool,
    pub dev_mode: bool,
    pub disable_hotkeys: bool,
    pub disable_hotkeys_on_fullscreen: bool,
    pub hotkey_repeat_limit: i32,
    pub show_clipboard_content_viewer: bool,
    pub show_file_delete_confirmation: bool,
    pub disable_upload: bool,
    pub show_multi_upload_warning: bool,
    pub show_large_file_size_warning: i32,
    pub use_machine_specific_uploaders_config: bool,
    pub custom_uploaders_config_path: Option<String>,
    pub custom_hotkeys_config_path: Option<String>,
    pub custom_screenshots_path2: Option<String>,

    // Actions toolbar
    pub actions_toolbar_list: Vec<HotkeyType>,
    pub actions_toolbar_run_at_startup: bool,
    pub actions_toolbar_position: DPoint,
    pub actions_toolbar_lock_position: bool,
    pub actions_toolbar_stay_top_most: bool,

    /// The Quick task menu's entries (`QuickTaskPresets`); a preset without after capture tasks is a separator.
    #[serde(deserialize_with = "super::task::null_as_default")]
    pub quick_task_presets: Vec<QuickTaskInfo>,

    /// Last recorded region (`ApplicationConfig.ScreenRecordRegion`), used by `ScreenRecordStartMethod::LastRegion`.
    pub screen_record_region: DRect,

    // Auto capture (`AutoCapture Form`)
    /// The region Auto capture captures, in desktop pixels; empty until one is picked.
    pub auto_capture_region: DRect,
    /// Seconds between captures (a `decimal` in ShareX).
    pub auto_capture_repeat_time: f64,
    pub auto_capture_minimize_to_tray: bool,
    pub auto_capture_wait_upload: bool,

    /// `SettingsBase.ApplicationVersion`: empty on the first run.
    pub application_version: String,

    /// Settings this port does not model yet, kept so saving does not drop them.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for ApplicationConfig {
    fn default() -> Self {
        Self {
            default_task_settings: TaskSettings::default(),
            show_start_screen: true,
            show_icon_pack_prompt: true,
            file_upload_default_directory: String::new(),
            video_editor_import_directory: String::new(),
            audio_editor_import_directory: String::new(),
            name_parser_auto_increment_number: 0,
            first_time_minimize_to_tray: true,
            screenshot_delay_just_once: false,
            language: SupportedLanguage::Automatic,
            show_tray: true,
            silent_run: false,
            tray_icon_progress_enabled: true,
            taskbar_progress_enabled: true,
            use_white_share_x_icon: false,
            remember_main_form_position: false,
            main_form_position: DPoint::default(),
            remember_main_form_size: false,
            main_form_size: DSize::default(),
            tray_left_click_action: HotkeyType::RectangleRegion,
            tray_left_double_click_action: HotkeyType::OpenMainWindow,
            tray_middle_click_action: HotkeyType::ClipboardUploadWithContentViewer,
            auto_check_update: true,
            update_channel: UpdateChannel::Release,
            theme_options: ThemeOptions::default(),
            use_custom_screenshots_path: false,
            custom_screenshots_path: String::new(),
            save_image_sub_folder_pattern: "%y-%mo".into(),
            save_image_sub_folder_pattern_window: String::new(),
            task_view_mode: TaskViewMode::ThumbnailView,
            show_task_bar: true,
            show_columns: true,
            task_list_view_column_widths: Vec::new(),
            image_preview: ImagePreviewVisibility::Automatic,
            image_preview_location: ImagePreviewLocation::Side,
            image_preview_width: 300,
            image_preview_height: 250,
            show_thumbnail_title: true,
            thumbnail_title_location: ThumbnailTitleLocation::Top,
            thumbnail_size: DSize {
                width: 200,
                height: 150,
            },
            thumbnail_click_action: ThumbnailViewClickAction::Default,
            hidden_tools: Vec::new(),
            recent_colors: Vec::new(),
            clipboard_content_formats: Vec::new(),
            upload_limit: 0,
            buffer_size_power: 5,
            max_upload_fail_retry: 1,
            history_save_tasks: true,
            history_check_url: false,
            history_save_ocr_text: false,
            history_settings: Default::default(),
            image_history_settings: Default::default(),
            recent_tasks_save: false,
            recent_tasks_max_count: 10,
            recent_tasks_show_in_main_window: true,
            recent_tasks_show_in_tray_menu: true,
            recent_tasks_tray_menu_most_recent_first: false,
            task_list_limit_enabled: false,
            task_list_limit: 10,
            binary_units: false,
            show_newest_task_first: true,
            workflows_only_show_edited: false,
            tray_auto_expand_capture_menu: false,
            browser_path: Some(String::new()),
            save_settings_after_task_completed: false,
            dev_mode: false,
            disable_hotkeys: false,
            disable_hotkeys_on_fullscreen: false,
            hotkey_repeat_limit: 500,
            show_clipboard_content_viewer: true,
            show_file_delete_confirmation: true,
            disable_upload: false,
            show_multi_upload_warning: true,
            show_large_file_size_warning: 100,
            use_machine_specific_uploaders_config: false,
            custom_uploaders_config_path: None,
            custom_hotkeys_config_path: None,
            custom_screenshots_path2: None,
            actions_toolbar_list: vec![
                HotkeyType::RectangleRegion,
                HotkeyType::PrintScreen,
                HotkeyType::ScreenRecorder,
                HotkeyType::None,
                HotkeyType::FileUpload,
                HotkeyType::ClipboardUploadWithContentViewer,
            ],
            actions_toolbar_run_at_startup: false,
            actions_toolbar_position: DPoint::default(),
            actions_toolbar_lock_position: false,
            actions_toolbar_stay_top_most: true,
            quick_task_presets: QuickTaskInfo::default_presets(),
            screen_record_region: DRect::default(),
            auto_capture_region: DRect::default(),
            auto_capture_repeat_time: 60.0,
            auto_capture_minimize_to_tray: true,
            auto_capture_wait_upload: true,
            application_version: String::new(),
            other: Map::new(),
        }
    }
}

/// A custom clipboard format (`ShareX.HelpersLib.ClipboardFormat`): a name for the menu and a pattern of
/// upload variables (`$url`, `$filename`, ...) and name parser variables (`%y`, ...). ShareX writes a string it
/// never set as `null`, read here as empty, which ShareX treats the same.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ClipboardFormat {
    #[serde(deserialize_with = "super::task::null_as_default")]
    pub description: String,
    #[serde(deserialize_with = "super::task::null_as_default")]
    pub format: String,
}

impl ClipboardFormat {
    pub fn new(description: impl Into<String>, format: impl Into<String>) -> Self {
        Self { description: description.into(), format: format.into() }
    }
}

/// A Quick task menu entry (`QuickTaskInfo`): a name and the tasks a capture continues with. ShareX writes the
/// name of a preset it never named (the default separator) as `null`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct QuickTaskInfo {
    pub name: Option<String>,
    pub after_capture_tasks: AfterCaptureTasks,
    pub after_upload_tasks: AfterUploadTasks,
}

impl QuickTaskInfo {
    pub fn new(name: &str, after_capture_tasks: AfterCaptureTasks, after_upload_tasks: AfterUploadTasks) -> Self {
        Self { name: Some(name.to_string()), after_capture_tasks, after_upload_tasks }
    }

    /// `IsValid`: a preset without after capture tasks is a separator.
    pub fn is_valid(&self) -> bool {
        !self.after_capture_tasks.is_empty()
    }

    /// `GetDefaultPresets`.
    pub fn default_presets() -> Vec<QuickTaskInfo> {
        use AfterCaptureTasks as C;
        use AfterUploadTasks as U;
        vec![
            Self::new("Save, Upload, Copy URL", C::SaveImageToFile | C::UploadImageToHost, U::CopyURLToClipboard),
            Self::new("Save, Copy image", C::SaveImageToFile | C::CopyImageToClipboard, U::None),
            Self::new("Save, Copy image file", C::SaveImageToFile | C::CopyFileToClipboard, U::None),
            Self::new("Annotate, Save, Upload, Copy URL", C::AnnotateImage | C::SaveImageToFile | C::UploadImageToHost, U::CopyURLToClipboard),
            Self::default(),
            Self::new("Upload, Copy URL", C::UploadImageToHost, U::CopyURLToClipboard),
            Self::new("Save", C::SaveImageToFile, U::None),
            Self::new("Copy image", C::CopyImageToClipboard, U::None),
            Self::new("Annotate", C::AnnotateImage, U::None),
        ]
    }

    /// `ToString`: the name, or without one the localized after capture tasks, and the after upload tasks when it
    /// uploads.
    pub fn label(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) {
            return name.to_string();
        }
        let mut parts: Vec<&str> = AfterCaptureTasks::ALL
            .iter()
            .filter(|(f, _)| self.after_capture_tasks.contains(*f))
            .map(|(f, _)| crate::text::after_capture_task_description(*f))
            .collect();
        if self.after_capture_tasks.contains(AfterCaptureTasks::UploadImageToHost) {
            parts.extend(
                AfterUploadTasks::ALL
                    .iter()
                    .filter(|(f, _)| self.after_upload_tasks.contains(*f))
                    .map(|(f, _)| crate::text::after_upload_task_description(*f)),
            );
        }
        parts.join(", ")
    }
}

/// `ApplicationThemeOptions`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ThemeOptions {
    pub theme: String,
    pub use_system_theme: bool,
    pub accent_color_hex: String,
    pub use_system_accent_color: bool,
    pub icon_pack: String,
    pub compact_mode: bool,
    pub always_expand_scroll_bars: bool,
    pub sidebar_spacing: Option<i32>,
    pub menu_spacing: Option<i32>,
    pub tool_menu_spacing: Option<i32>,
    pub settings_spacing: Option<i32>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for ThemeOptions {
    fn default() -> Self {
        Self {
            theme: "Dark".into(),
            use_system_theme: false,
            accent_color_hex: "#09AAFF".into(),
            use_system_accent_color: false,
            icon_pack: "Vivid".into(),
            compact_mode: false,
            always_expand_scroll_bars: true,
            sidebar_spacing: None,
            menu_spacing: None,
            tool_menu_spacing: None,
            settings_spacing: None,
            other: Map::new(),
        }
    }
}

/// Whether the update check is switched off: by the `DisableUpdateCheck` key of `ApplicationConfig.json`, or else by
/// the system policy (read only when the key is off). Either one switches it off; neither can force it on.
pub fn update_check_disabled(json_key: bool, policy: impl FnOnce() -> bool) -> bool {
    json_key || policy()
}

impl ApplicationConfig {
    /// A setting this port does not model as a field, by its JSON path (`"ProxySettings.Host"`).
    pub fn other_value(&self, path: &str) -> Option<&Value> {
        let mut parts = path.split('.');
        let mut v = self.other.get(parts.next()?)?;
        for p in parts {
            v = v.get(p)?;
        }
        Some(v)
    }

    /// `SystemOptions.DisableUpdateCheck`: when set, the update check never contacts GitHub, the About window has no
    /// update panel and the Updates settings are hidden. On when either the C# app's Windows registry policy
    /// (`SOFTWARE\ShareX` `DisableUpdateCheck`, `HKEY_LOCAL_MACHINE` then `HKEY_CURRENT_USER`, read once per run) or
    /// the `DisableUpdateCheck` key of `ApplicationConfig.json` is on. The JSON key is kept through the `other` map so
    /// a file with it loads and saves unchanged, and is the switch off Windows (D042).
    pub fn disable_update_check(&self) -> bool {
        update_check_disabled(self.disable_update_check_key(), crate::sys::disable_update_check_policy)
    }

    /// The `DisableUpdateCheck` key of `ApplicationConfig.json` alone, without the registry policy.
    pub fn disable_update_check_key(&self) -> bool {
        self.switched_on("DisableUpdateCheck")
    }

    /// Whether ShareX may put a new version in place by itself.
    ///
    /// The `DisableSelfUpdate` key of `ApplicationConfig.json` switches the download and the staging of a release
    /// off: the check may still say that a newer version is there, and the release page is still offered, but
    /// nothing is downloaded and nothing is written. The `DisableUpdateCheck` key switches the check off as well,
    /// and a check that never runs never stages anything, so it counts as the self-update being off too.
    ///
    /// The key is kept in the `other` map, the same way `DisableUpdateCheck` is, so that a file with it loads and
    /// saves unchanged.
    pub fn disable_self_update(&self) -> bool {
        self.disable_self_update_key() || self.disable_update_check()
    }

    /// The `DisableSelfUpdate` key of `ApplicationConfig.json` alone, without the registry policy.
    pub fn disable_self_update_key(&self) -> bool {
        self.switched_on("DisableSelfUpdate")
    }

    /// `Convert.ToBoolean` on a stored value: `true`, a non-zero number or the text "true" (any case) is on; missing,
    /// null, `false`, 0 and any other text are off.
    fn switched_on(&self, path: &str) -> bool {
        match self.other_value(path) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
            Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    pub fn other_bool(&self, path: &str, default: bool) -> bool {
        self.other_value(path)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    pub fn other_i64(&self, path: &str, default: i64) -> i64 {
        self.other_value(path)
            .and_then(Value::as_i64)
            .unwrap_or(default)
    }

    pub fn other_str(&self, path: &str) -> String {
        self.other_value(path)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// Sets a setting by its JSON path, creating the objects on the way.
    pub fn set_other(&mut self, path: &str, value: Value) {
        let parts: Vec<&str> = path.split('.').collect();
        let (last, parents) = parts.split_last().expect("path");
        let mut map = &mut self.other;
        for p in parents {
            let entry = map
                .entry(p.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            map = entry.as_object_mut().unwrap();
        }
        map.insert(last.to_string(), value);
    }
}
