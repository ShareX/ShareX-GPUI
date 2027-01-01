//! The ShareX application (`ShareX` project): settings, the main window, global hotkeys, jobs and the capture
//! tasks.

pub mod about_window;
pub mod analyze_image_options;
pub mod analyze_image_window;
pub mod animated_gif_maker_window;
pub mod animated_gif_trimmer_window;
pub mod audio_editor;
pub mod before_upload_window;
pub mod borderless_window_window;
pub mod after_capture_window;
pub mod after_upload_window;
pub mod actions_toolbar;
pub mod actions_toolbar_editor;
mod app_icon;
pub mod app_settings;
pub mod csharp_takeover;
pub mod custom_uploader_settings;
pub mod debug_log_window;
pub mod destination_form;
pub mod destination_menu_model;
mod destination_accounts;
mod destination_fields;
mod destination_pages;
pub mod destination_settings;
// The instances and routes screens (R008), built only with `routes-ui`.
#[cfg(feature = "routes-ui")]
pub mod destination_routes;
#[cfg(feature = "routes-ui")]
mod destination_ftp_view;
#[cfg(feature = "routes-ui")]
mod destination_s3_view;
#[cfg(feature = "routes-ui")]
mod destination_settings_form_view;
pub mod display_diagnostics;
pub mod display_diagnostics_window;
mod dialog_style;
pub mod directory_indexer_window;
pub mod drag_drop_upload;
pub mod error_window;
pub mod file_exist_window;
pub mod clipboard_viewer_window;
pub mod color_picker_window;
pub mod hash_checker_window;
pub mod history;
pub mod hotkey_settings;
pub mod hotkey_snippets;
pub mod hotkeys;
pub mod icon_converter_window;
pub mod icon_pack_prompt;
mod idle_trim;
pub mod image_combiner_window;
pub mod auto_capture_window;
pub mod background_remover_window;
pub mod comparison_slider;
pub mod image_comparer_window;
pub mod image_converter_window;
pub mod image_list;
pub mod image_preview;
pub mod image_resizer_window;
pub mod image_splitter_window;
pub mod image_thumbnailer_window;
pub mod image_effects_window;
pub mod image_watermark_window;
pub mod image_viewer;
pub mod inspect_window;
pub mod integration;
pub mod jobs;
pub mod main_window;
pub mod menus;
pub mod message_box;
pub mod metadata_window;
#[cfg(feature = "routes-ui")]
pub mod migration_report;
pub mod monitor_test_window;
pub mod mouse_highlighter;
pub mod mouse_highlighter_settings;
pub mod notification;
pub mod network_monitor_window;
pub mod oauth_listener_window;
pub mod ocr_models;
pub mod ocr_window;
pub mod pin_to_screen;
pub mod recent_tasks;
pub mod remote_storage_browser;
pub mod pin_to_screen_options;
pub mod photo_editor;
pub mod picker_types;
pub(crate) mod platform;
pub(crate) mod progress_ui;
pub mod qr_code_window;
pub mod quick_task_menu;
pub mod quick_task_menu_editor;
pub mod response_window;
pub mod ruler;
pub mod screen_color_picker;
mod screen_grab;
mod screen_overlay;
pub mod screen_recording;
pub mod scrolling_capture_window;
pub mod start_screen;
pub mod settings_transfer;
pub(crate) mod startup;
mod startup_log;
pub use startup_log::process_started;
mod tool_preview;
mod tool_style;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod window_tests;
pub mod print;
pub mod print_window;
pub mod sound;
pub mod state;
mod sys;
pub mod task_settings;
pub mod theme;
pub mod tasks;
pub mod unsaved;
pub mod upload;
pub mod upload_confirmation_window;
pub mod upload_dialogs;
pub mod update_check;
pub mod upload_info;
pub mod upload_jobs;
pub mod video_converter_window;
pub mod video_editor;
pub mod video_player;
pub mod video_thumbnailer_window;
pub mod trimmer_timeline;
pub mod video_trimmer;
pub mod watch_folders;
pub(crate) mod window_drag;
pub mod tray;
#[cfg(test)]
mod single_instance_windows;
pub(crate) mod tray_menu;

use gpui::App;
use sharex_core::settings::TaskSettings;
use sharex_core::{AppPaths, HotkeyType};
use sharex_updater::slots::{Slot, SlotStore};
use sharex_uploaders::custom::CustomUploaderDestinationType;
use sharex_uploaders::CustomUploaderItem;
use state::AppState;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A parsed command line entry (`CLICommand` in `ShareX.HelpersLib/CLI/CLIManager.cs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliCommand {
    pub command: String,
    pub parameter: Option<String>,
    pub is_command: bool,
}

impl CliCommand {
    pub fn check_command(&self, expected: &str) -> bool {
        !self.command.is_empty() && self.command.eq_ignore_ascii_case(expected)
    }
}

/// Command line options (`ShareXCLIManager` and `CLIManager`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartOptions {
    pub args: Vec<String>,
    /// Parsed `CLIManager` commands and positional arguments in invocation order.
    pub commands: Vec<CliCommand>,
    /// `-silent` or `-s`: start without showing the main window.
    pub silent: bool,
    /// `-NoHotkeys` (`StartupOptions.IgnoreHotkeyWarning`): no message about hotkeys that could not be registered.
    pub ignore_hotkey_warning: bool,
    /// `-AutoClose` (`StartupOptions.AutoClose`): ShareX exits once a task ends and none is queued or running. Only
    /// the first launch's.
    pub auto_close: bool,
}

/// Browser extension native messaging action (`NativeMessagingAction`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeMessagingAction {
    #[default]
    None,
    UploadImage,
    UploadVideo,
    UploadAudio,
    UploadText,
    ShortenURL,
}

impl NativeMessagingAction {
    fn from_value(v: &serde_json::Value) -> Self {
        match v {
            serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "uploadimage" => Self::UploadImage,
                "uploadvideo" => Self::UploadVideo,
                "uploadaudio" => Self::UploadAudio,
                "uploadtext" => Self::UploadText,
                "shortenurl" => Self::ShortenURL,
                _ => Self::None,
            },
            serde_json::Value::Number(n) => match n.as_u64() {
                Some(1) => Self::UploadImage,
                Some(2) => Self::UploadVideo,
                Some(3) => Self::UploadAudio,
                Some(4) => Self::UploadText,
                Some(5) => Self::ShortenURL,
                _ => Self::None,
            },
            _ => Self::None,
        }
    }
}

/// Payload deserialized from `-NativeMessagingInput <file.json>` (`NativeMessagingInput`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeMessagingInput {
    pub action: NativeMessagingAction,
    pub url: String,
    pub text: String,
    pub title: String,
}

impl NativeMessagingInput {
    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        let v: serde_json::Value = serde_json::from_str(sharex_core::settings::strip_bom(text))?;
        let obj = v.as_object().ok_or_else(|| anyhow::anyhow!("NativeMessagingInput must be a JSON object"))?;
        let field = |name: &str| obj.get(name).or_else(|| obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v));
        let get_str = |name: &str| field(name).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let action = field("Action").map(NativeMessagingAction::from_value).unwrap_or_default();
        Ok(Self {
            action,
            url: get_str("URL"),
            text: get_str("Text"),
            title: get_str("Title"),
        })
    }
}

fn is_parameterless_startup_flag(name: &str) -> bool {
    ["silent", "s", "portable", "p", "sandbox", "nohotkeys", "multi", "m"]
        .iter()
        .any(|flag| name.eq_ignore_ascii_case(flag))
}

/// A start option that decides how the process is set up (data folder, sandbox, hotkeys, single instance), as
/// `StartOptions::parse` names it: a running ShareX cannot change these, so it refuses them from a later launch.
pub fn is_process_setup_flag(name: &str) -> bool {
    is_parameterless_startup_flag(name) && !name.eq_ignore_ascii_case("silent") && !name.eq_ignore_ascii_case("s")
}

fn is_slash_startup_flag(arg: &str) -> bool {
    let Some(name) = arg.strip_prefix('/') else { return false };
    is_parameterless_startup_flag(name) && !Path::new(arg).exists()
}

fn has_extension_ignore_case(path: &str, ext: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn resolve_cli_file_path(raw: &str) -> Option<PathBuf> {
    let expanded = PathBuf::from(sharex_core::paths::expand_folder_variables(raw));
    if expanded.is_file() {
        return Some(expanded);
    }
    let abs = sharex_core::paths::absolute_path(raw);
    abs.is_file().then_some(abs)
}

fn resolve_cli_existing_path(raw: &str) -> Option<PathBuf> {
    let expanded = PathBuf::from(sharex_core::paths::expand_folder_variables(raw));
    if expanded.exists() {
        return Some(expanded);
    }
    let abs = sharex_core::paths::absolute_path(raw);
    abs.exists().then_some(abs)
}

impl StartOptions {
    /// Parses CLI arguments using `CLIManager` rules (`-command [parameter]` and positional paths/URLs). Only the flags
    /// are read here; the commands run, and their files are looked for, in [`use_command_line_args`].
    pub fn parse(args: Vec<String>) -> Self {
        let mut commands: Vec<CliCommand> = Vec::new();
        let mut last_command_idx: Option<usize> = None;

        for raw in &args {
            if raw.is_empty() {
                last_command_idx = None;
                continue;
            }
            if raw.starts_with('-') {
                let name = raw.trim_start_matches('-');
                if name.is_empty() {
                    last_command_idx = None;
                    continue;
                }
                // `-AutoClose` is a flag too: a file or URL after it is what to upload, not its value.
                let parameterless = is_parameterless_startup_flag(name) || name.eq_ignore_ascii_case("AutoClose");
                commands.push(CliCommand { command: name.to_string(), parameter: None, is_command: true });
                last_command_idx = if parameterless { None } else { Some(commands.len() - 1) };
            } else if is_slash_startup_flag(raw) {
                commands.push(CliCommand { command: raw[1..].to_string(), parameter: None, is_command: true });
                last_command_idx = None;
            } else if let Some(idx) = last_command_idx {
                commands[idx].parameter = Some(raw.clone());
                last_command_idx = None;
            } else {
                commands.push(CliCommand { command: raw.clone(), parameter: None, is_command: false });
            }
        }

        let mut o = StartOptions { args, commands, ..Default::default() };
        for cmd in &o.commands {
            if cmd.is_command {
                if cmd.check_command("silent") || cmd.check_command("s") {
                    o.silent = true;
                } else if cmd.check_command("NoHotkeys") {
                    o.ignore_hotkey_warning = true;
                } else if cmd.check_command("AutoClose") {
                    o.auto_close = true;
                }
            }
        }
        o
    }
}

/// `ShareXCLIManager.FindCLITask`: finds the hotkey task whose display name matches `-task <name>`, resolved
/// against the default task settings.
pub fn find_cli_task(commands: &[CliCommand], state: &AppState) -> Option<TaskSettings> {
    let name = commands.iter().find_map(|c| {
        (c.is_command && c.check_command("task"))
            .then_some(c.parameter.as_deref())
            .flatten()
            .filter(|s| !s.is_empty())
    })?;
    state
        .hotkeys
        .hotkeys
        .iter()
        .find(|h| h.task_settings.display_name() == name)
        .map(|h| state.resolve(&h.task_settings))
}

/// `ShareXCLIManager.CheckCLIWorkflow`: finds the hotkey workflow with `job != HotkeyType::None` whose display
/// name matches `<name>`.
pub fn find_cli_workflow(name: &str, state: &AppState) -> Option<TaskSettings> {
    if name.is_empty() {
        return None;
    }
    state
        .hotkeys
        .hotkeys
        .iter()
        .find(|h| h.task_settings.job != HotkeyType::None && h.task_settings.display_name() == name)
        .map(|h| h.task_settings.clone())
}

/// `TaskHelpers.ImportCustomUploader`'s confirmation: the destinations it would be active for
/// (`images/texts/files/URLs`, translated), or `None` for an uploader with no destination type, which is only offered
/// to be added.
pub fn custom_uploader_destinations_text(dest: CustomUploaderDestinationType) -> Option<String> {
    use sharex_l10n::{main as m, tr};
    let mut list = Vec::new();
    if dest.contains(CustomUploaderDestinationType::ImageUploader) {
        list.push(tr(m::TaskHelpers_DestinationImages));
    }
    if dest.contains(CustomUploaderDestinationType::TextUploader) {
        list.push(tr(m::TaskHelpers_DestinationTexts));
    }
    if dest.contains(CustomUploaderDestinationType::FileUploader) {
        list.push(tr(m::TaskHelpers_DestinationFiles));
    }
    if dest.contains(CustomUploaderDestinationType::URLShortener) || dest.contains(CustomUploaderDestinationType::URLSharingService) {
        list.push(tr(m::TaskHelpers_DestinationUrls));
    }
    (!list.is_empty()).then(|| list.join("/"))
}

/// The uploader as `TaskHelpers.ImportCustomUploader`'s question names it: its name (`ToString`) followed by the host
/// its requests go to, as in `My uploader (upload.example.com)`. The name is the file's own and says nothing about
/// where uploads go, so the host is what tells the user that. It is left out when the name is the host already, or
/// was made from the request URL, and when the request URL has no host. A host that is a `{...}` template is shown as
/// it is written.
pub fn custom_uploader_import_label(item: &CustomUploaderItem) -> String {
    let name = item.display_name();
    let host = request_url_host(&item.request_url);
    if item.name.is_empty() || host.is_empty() || name.eq_ignore_ascii_case(&host) {
        name
    } else {
        format!("{name} ({host})")
    }
}

/// The host (with its port) of a custom uploader's request URL, without a user name or password, or empty when the
/// URL has none. A URL without a scheme is taken as starting with its host. Control and text direction characters
/// are dropped, so the host shows as the characters it is made of.
fn request_url_host(url: &str) -> String {
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let is_hidden = |c: char| c.is_control() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    host.chars().filter(|&c| !is_hidden(c)).collect::<String>().trim().to_string()
}

/// `TaskHelpers.ImportCustomUploader`: reads a `.sxcu` file and asks first, as ShareX does: "add it?" for an uploader
/// with no destination type, else "set it as the active custom uploader for images/texts/...?" (Yes adds and
/// activates it, No only adds it, Cancel does nothing). A file that can't be read shows the error.
pub fn import_custom_uploader(path: &Path, cx: &mut App) {
    use crate::message_box::{Buttons, DialogResult, Icon, MessageBox};
    use sharex_l10n::{main as m, tr};
    let item = match CustomUploaderItem::from_file(path) {
        Ok(item) => item,
        Err(e) => {
            log::error!("importing custom uploader {} failed: {e:#}", path.display());
            crate::message_box::show_error(format!("{e:#}"), "ShareX".into(), |_| {}, cx);
            return;
        }
    };
    let name = custom_uploader_import_label(&item);
    let destinations = custom_uploader_destinations_text(item.destination_type);
    let (text, buttons) = match &destinations {
        None => (tr(m::TaskHelpers_AddCustomUploaderConfirmation).replace("{0}", &name), Buttons::YesNo),
        Some(d) => (tr(m::TaskHelpers_SetActiveCustomUploaderConfirmation).replace("{0}", &name).replace("{1}", d), Buttons::YesNoCancel),
    };
    let mb = MessageBox::new(text, tr(m::TaskHelpers_CustomUploaderConfirmationTitle).to_owned(), buttons).icon(Icon::Question);
    let path = path.to_path_buf();
    crate::message_box::show_over_active(
        mb,
        move |result, _, cx| {
            let activate = match (result, destinations.is_some()) {
                (DialogResult::Yes, true) => true,
                (DialogResult::No, true) | (DialogResult::Yes, false) => false,
                _ => return,
            };
            let index = add_custom_uploader(item, activate, AppState::get_mut(cx));
            log::info!("imported custom uploader #{index} from {}", path.display());
            main_window::refresh(cx);
        },
        cx,
    );
}

/// [`import_custom_uploader`] for a file, adding it as active (the tests' shortcut past the question).
#[cfg(test)]
fn import_custom_uploader_into_state(path: &Path, state: &mut AppState) -> anyhow::Result<usize> {
    let item = CustomUploaderItem::from_file(path)?;
    Ok(add_custom_uploader(item, true, state))
}

/// Appends `item` to the custom uploaders and, with `activate`, makes it the selected custom uploader and the default
/// task's destination for each of its types; then saves.
pub fn add_custom_uploader(item: CustomUploaderItem, activate: bool, state: &mut AppState) -> usize {
    let dest = item.destination_type;
    state.uploaders.custom_uploaders_list.push(item);
    let index = state.uploaders.custom_uploaders_list.len() - 1;
    let idx = index as i32;
    if !activate {
        state.save();
        return index;
    }

    if dest.contains(CustomUploaderDestinationType::ImageUploader) {
        state.uploaders.custom_image_uploader_selected = idx;
        state.config.default_task_settings.image_destination = "CustomImageUploader".into();
    }
    if dest.contains(CustomUploaderDestinationType::TextUploader) {
        state.uploaders.custom_text_uploader_selected = idx;
        state.config.default_task_settings.text_destination = "CustomTextUploader".into();
    }
    if dest.contains(CustomUploaderDestinationType::FileUploader) {
        state.uploaders.custom_file_uploader_selected = idx;
        state.config.default_task_settings.file_destination = "CustomFileUploader".into();
    }
    if dest.contains(CustomUploaderDestinationType::URLShortener) {
        state.uploaders.custom_url_shortener_selected = idx;
        state.config.default_task_settings.url_shortener_destination = "CustomURLShortener".into();
    }
    if dest.contains(CustomUploaderDestinationType::URLSharingService) {
        state.uploaders.custom_url_sharing_service_selected = idx;
        state.config.default_task_settings.url_sharing_service_destination = "CustomURLSharingService".into();
    }

    state.save();
    index
}

fn check_custom_uploader(cmd: &CliCommand, cx: &mut App) -> bool {
    if !cmd.check_command("CustomUploader") {
        return false;
    }
    if let Some(raw) = cmd.parameter.as_deref().filter(|s| has_extension_ignore_case(s, "sxcu")) {
        match resolve_cli_file_path(raw) {
            Some(path) => import_custom_uploader(&path, cx),
            None => log::warn!("custom uploader file not found: {raw}"),
        }
    }
    true
}

/// `CheckImageEffect`: `-ImageEffect <file.sxie>` imports the image effect package.
fn check_image_effect(cmd: &CliCommand, cx: &mut App) -> bool {
    if !cmd.check_command("ImageEffect") {
        return false;
    }
    if let Some(raw) = cmd.parameter.as_deref().filter(|s| has_extension_ignore_case(s, "sxie")) {
        match resolve_cli_file_path(raw) {
            Some(path) => image_effects_window::import_package_file(&path, cx),
            None => log::warn!("image effect file not found: {raw}"),
        }
    }
    true
}

fn check_cli_hotkey(cmd: &CliCommand, cx: &mut App) -> bool {
    let Some(job) = HotkeyType::from_name(&cmd.command) else {
        return false;
    };
    if job == HotkeyType::None {
        return true;
    }
    // A forwarded `sharex -RectangleRegion` (a compositor key binding) starts here; the second process's own start
    // is not counted.
    sharex_capture::profile::start(&format!("command -{} received", cmd.command));
    match cli_hotkey_file(cmd.parameter.as_deref(), resolve_cli_file_path) {
        CliHotkeyFile::None => jobs::execute_job_with_file(job, None, None, cx),
        CliHotkeyFile::Found(path) => jobs::execute_job_with_file(job, None, Some(path), cx),
        CliHotkeyFile::Missing(text) => {
            log::error!("file not found for -{}: {text}", cmd.command);
            message_box::show_over_active(message_box::MessageBox::error(text), |_, _, _| {}, cx);
        }
    }
    true
}

/// The file a hotkey command such as `-StripMetadata <file>` runs with (`ShareXCLIManager.CheckParameterForFilePath`).
#[derive(Debug, PartialEq, Eq)]
enum CliHotkeyFile {
    /// No parameter: the job runs as from its hotkey.
    None,
    /// The parameter names an existing file.
    Found(PathBuf),
    /// The parameter names no file: the job does not run and this error text is shown. C# throws
    /// `FileNotFoundException` here and only logs it; the box is ours (D063).
    Missing(String),
}

/// Decides [`CliHotkeyFile`] for the hotkey command's parameter, with `resolve` finding the file
/// ([`resolve_cli_file_path`] outside tests). The check runs in the instance that runs the job, which is the running
/// instance for a forwarded launch: the forwarding process starts no UI (`forwarded_launch_needs_window`), and it already
/// made an existing relative file absolute before sending.
fn cli_hotkey_file(parameter: Option<&str>, resolve: impl FnOnce(&str) -> Option<PathBuf>) -> CliHotkeyFile {
    match parameter.filter(|s| !s.is_empty()) {
        None => CliHotkeyFile::None,
        Some(raw) => match resolve(raw) {
            Some(path) => CliHotkeyFile::Found(path),
            None => CliHotkeyFile::Missing(missing_file_text(raw)),
        },
    }
}

/// The error for a hotkey command's file that isn't there: "File does not exist:" and the path, as opening a file
/// that is gone says ([`message_box::file_not_exist_box`]).
fn missing_file_text(path: &str) -> String {
    format!("{}\n{path}", sharex_l10n::tr(sharex_l10n::helpers::Helpers_OpenFile_File_not_exist_))
}

fn check_cli_workflow(cmd: &CliCommand, cx: &mut App) -> bool {
    if !cmd.check_command("workflow") {
        return false;
    }
    if let Some(name) = cmd.parameter.as_deref().filter(|s| !s.is_empty()) {
        if let Some(task) = find_cli_workflow(name, AppState::get(cx)) {
            jobs::execute_job(task.job, Some(task), cx);
        } else {
            log::warn!("workflow not found: {name}");
        }
    }
    true
}

/// What a browser extension message starts (`TaskHelpers.HandleNativeMessagingInput`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum NativeMessagingJob {
    /// A `data:` image is uploaded as an image; any other URL is downloaded (processed as an image with
    /// `ProcessImagesDuringExtensionUpload`) and uploaded.
    UploadImage(String),
    /// `UploadManager.DownloadAndUploadFile`.
    DownloadAndUpload(String),
    /// `UploadManager.UploadText`.
    UploadText(String),
    /// `UploadManager.ShortenURL`.
    ShortenUrl(String),
}

fn native_messaging_job(input: NativeMessagingInput) -> Option<NativeMessagingJob> {
    let url = Some(input.url).filter(|u| !u.is_empty());
    let text = Some(input.text).filter(|t| !t.is_empty());
    match input.action {
        NativeMessagingAction::UploadImage => url.map(NativeMessagingJob::UploadImage),
        NativeMessagingAction::UploadVideo | NativeMessagingAction::UploadAudio => url.map(NativeMessagingJob::DownloadAndUpload),
        NativeMessagingAction::UploadText => text.map(NativeMessagingJob::UploadText),
        NativeMessagingAction::ShortenURL => url.map(NativeMessagingJob::ShortenUrl),
        // Older extensions send no action: a URL, else the text.
        NativeMessagingAction::None => url.map(NativeMessagingJob::DownloadAndUpload).or(text.map(NativeMessagingJob::UploadText)),
    }
}

fn dispatch_native_messaging_input(input: NativeMessagingInput, task: TaskSettings, cx: &mut App) {
    match native_messaging_job(input) {
        Some(NativeMessagingJob::UploadImage(url)) => upload_jobs::upload_data_url_or_download_image(url, task, cx),
        Some(NativeMessagingJob::DownloadAndUpload(url)) => upload_jobs::download_and_upload_file(url, task, cx),
        Some(NativeMessagingJob::UploadText(text)) => upload_jobs::upload_text(text, task, false, cx),
        Some(NativeMessagingJob::ShortenUrl(url)) => upload_jobs::shorten_url(url, task, cx),
        None => {}
    }
}

/// The start of the name of the file the browser host writes each message to
/// (`sharex-native-messaging-<pid>-<time in hex>-<attempt>.json` in the temp folder, `create_unique` in
/// `sharex-native-messaging-host/src/host.rs`). The host is a small executable with no dependencies, so the two keep
/// this name each on their own: a change to one is a change to both.
const HOST_MESSAGE_FILE_PREFIX: &str = "sharex-native-messaging-";

/// Whether `path` is a message file the browser host wrote: named as the host names it, directly in `temp_dir`. Only
/// such a file is deleted once read, so `-NativeMessagingInput` given any other path (by hand, or by another program
/// that starts ShareX) reads it and leaves it where it is.
fn is_host_message_file(path: &Path, temp_dir: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(parts) = name.strip_prefix(HOST_MESSAGE_FILE_PREFIX).and_then(|rest| rest.strip_suffix(".json")) else {
        return false;
    };
    let parts: Vec<&str> = parts.split('-').collect();
    let named_by_host = match parts.as_slice() {
        [pid, time, attempt] => {
            let digits = |s: &str, radix: u32| !s.is_empty() && s.chars().all(|c| c.is_digit(radix));
            digits(pid, 10) && digits(time, 16) && digits(attempt, 10)
        }
        _ => false,
    };
    if !named_by_host {
        return false;
    }
    // Compared once both are resolved, so a `..`, a link or a short (8.3) name in either path doesn't tell them apart.
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    match (std::fs::canonicalize(parent), std::fs::canonicalize(temp_dir)) {
        (Ok(parent), Ok(temp)) => parent == temp,
        _ => false,
    }
}

fn check_native_messaging_input(cmd: &CliCommand, task: TaskSettings, cx: &mut App) -> bool {
    if !cmd.check_command("NativeMessagingInput") {
        return false;
    }
    if let Some(raw) = cmd.parameter.as_deref().filter(|s| has_extension_ignore_case(s, "json")) {
        if let Some(path) = resolve_cli_file_path(raw) {
            let content = std::fs::read_to_string(&path);
            if is_host_message_file(&path, &std::env::temp_dir()) {
                let _ = std::fs::remove_file(&path);
            }
            match content.map_err(anyhow::Error::from).and_then(|s| NativeMessagingInput::from_json(&s)) {
                Ok(input) => dispatch_native_messaging_input(input, task, cx),
                Err(e) => log::error!("reading native messaging input {} failed: {e:#}", path.display()),
            }
        } else {
            log::warn!("native messaging input file not found: {raw}");
        }
    }
    true
}

/// What a positional argument uploads: an HTTP or HTTPS URL to download, or an existing file or folder.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CliUpload {
    Url(String),
    Path(PathBuf),
}

/// The upload a positional argument asks for, or `None` for an argument that is neither (`UseCommandLineArgs`).
pub(crate) fn positional_upload(arg: &str) -> Option<CliUpload> {
    if upload_jobs::is_valid_http_url(arg) {
        Some(CliUpload::Url(arg.trim().to_string()))
    } else {
        resolve_cli_existing_path(arg).map(CliUpload::Path)
    }
}

/// Runs parsed CLI commands and positional file/folder/URL uploads (`ShareXCLIManager.UseCommandLineArgs`).
fn use_command_line_args(options: &StartOptions, cx: &mut App) {
    let explicit_task = find_cli_task(&options.commands, AppState::get(cx));
    let mut files_to_upload = Vec::new();

    for cmd in &options.commands {
        if cmd.is_command {
            let handled = check_custom_uploader(cmd, cx)
                || check_image_effect(cmd, cx)
                || check_cli_hotkey(cmd, cx)
                || check_cli_workflow(cmd, cx);
            if !handled && cmd.check_command("NativeMessagingInput") {
                // `CheckNativeMessagingInput` passes no task settings, so `-task` does not apply: always the defaults.
                let task = AppState::get(cx).default_task_settings();
                check_native_messaging_input(cmd, task, cx);
            }
            continue;
        }

        match positional_upload(&cmd.command) {
            Some(CliUpload::Url(url)) => {
                let task = explicit_task.clone().unwrap_or_else(|| AppState::get(cx).default_task_settings());
                upload_jobs::download_and_upload_file(url, task, cx);
            }
            Some(CliUpload::Path(path)) => files_to_upload.push(path),
            None => {}
        }
    }

    if !files_to_upload.is_empty() {
        let task = explicit_task.unwrap_or_else(|| AppState::get(cx).default_task_settings());
        for file in files_to_upload {
            upload_jobs::upload_file(file, task.clone(), cx);
        }
    }
}

/// Starts ShareX: loads the settings, applies the theme and language, registers the hotkeys and opens the main
/// window.
pub fn run(options: StartOptions, cx: &mut App) {
    let startup = AppPaths::detect_startup(&options.args);
    run_detected(options, startup, cx);
}

/// [`run`] with the personal folder already detected (`PersonalPathManager.Initialize` runs once, before the single
/// instance check), so its errors are shown here even when the caller detected it.
pub fn run_detected(options: StartOptions, startup: sharex_core::paths::PersonalPathStartup, cx: &mut App) {
    // X11: the screen's size as GPUI saw it, for the overlays' scale (#1442).
    sharex_ui::native::connect_x11_early();
    // X11: GPUI's scale, for the windows that place themselves from the monitors' rects (#1490).
    let gpui_x11_scale = sharex_region::overlay::remember_gpui_scale(cx);
    // The Image Editor's effects draw their text through the Photo editor's glyph pipeline, as SkiaSharp draws it.
    sharex_photo_editor::effect_text::install();
    let paths = startup.paths;
    if let Some(file) = paths.log_file() {
        let result = sharex_core::debug_log::get().set_file(&file);
        if let Err(e) = result {
            log::warn!("cannot write the log file {}: {e}", file.display());
        }
    }
    startup_log::write(&paths, startup.detection_method.as_ref().map(ToString::to_string));
    startup_log::write_flags(&options, &paths);
    // KDE: what direct screenshots need is set up now, so that the first capture does not wait for it.
    // It writes a file, which `-sandbox` must not.
    if !paths.sandbox {
        sharex_capture::prepare_capture();
        sys::startup::refresh();
    }
    if let Some(scale) = gpui_x11_scale {
        log::info!("X11: GPUI's scale is {scale}; windows placed from the monitors use it");
    }
    // Linux and macOS: the passwords and tokens C# saves encrypted go to the system's secret store, not the file
    // (#1282). Asked for at the first save, so it costs the start nothing.
    sharex_uploaders::legacy_secrets::set_up_secret_store(&paths);
    let mut state = AppState::load(paths);
    // The settings files that could not be read are shown with the personal folder errors, before any window.
    let mut startup_errors = startup.errors;
    startup_errors.extend(state.take_unreadable_settings());
    startup_errors.extend(migrate_history(&state.paths));
    // `CleanupManager.CleanupAsync`: the oldest settings backups and log files, off the start's path.
    let (cleanup_paths, cleanup_config) = (state.paths.clone(), state.config.clone());
    sharex_ui::large_stack::spawn("startup-cleanup", move || {
        sharex_core::cleanup::cleanup(&cleanup_paths, &cleanup_config);
    })
    .detach();
    state.paths.create_folders(&state.screenshots_folder());
    integration::register_missing_file_types(state.paths.portable, state.paths.sandbox);
    let silent = options.silent || state.config.silent_run;
    let start_screen = start_screen::should_show(&state.config, state.paths.sandbox);
    cx.set_global(state);
    // Before any window opens, so every window, the start screen and the startup error boxes too, shows it.
    bind_white_icon(cx);
    state::watch_save_failures(cx);
    apply_theme(cx);
    theme::watch_system(cx);
    init_screen_color_picker(cx);
    apply_language(cx);
    notification::init(cx);
    // ShareX keeps running in the tray when its windows close; `exit` quits.
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.on_app_quit(|cx| {
        close_sequence(cx);
        sharex_capture::release_capture();
        async {}
    })
    .detach();
    // `MainForm` answers `WM_QUERYENDSESSION` for `ENDSESSION_CLOSEAPP` with `RegisterApplicationRestart("-silent")`.
    sys::register_restart_after_update_or_reboot();
    // The personal folder errors come before any other window (`PersonalPathManager.Initialize`). Then the start
    // screen, and ShareX starts when it closes (`Program.cs`).
    message_box::show_startup_errors(
        startup_errors,
        move |cx| {
            if start_screen {
                start_screen::show(move |cx| start(options, silent, cx), cx);
            } else {
                start(options, silent, cx);
            }
        },
        cx,
    );
}

/// `SettingManager.MigrateHistoryFile`: the history of a ShareX version from before the database moves into it, before
/// anything is added to it.
fn migrate_history(paths: &AppPaths) -> Option<sharex_core::paths::StartupError> {
    if paths.sandbox {
        return None;
    }
    let file = paths.old_history_file();
    match sharex_history::json_file::migrate(&file, &paths.history_file(), &paths.backup_folder()) {
        Ok(moved) => {
            if moved {
                log::info!("the history file {} moved into {}", file.display(), paths.history_file().display());
            }
            None
        }
        Err(e) => {
            log::error!("migrating the history file failed: {e:#}");
            Some(sharex_core::paths::StartupError::Migration { error: format!("{e:#}") })
        }
    }
}

/// What a launch that handed its arguments to the running instance still does: nothing, unless the personal folder
/// detection had errors to show (`PersonalPathManager.Initialize` shows them before the single instance check in C#).
/// The hotkey path forwards on every key press, so a launch without errors must not start the UI.
pub fn forwarded_launch_needs_window(startup: &sharex_core::paths::PersonalPathStartup) -> bool {
    !startup.errors.is_empty()
}

/// The theme, icon and language of the settings saved in `paths`, for a process that shows a message box and never loads
/// the app's state.
fn set_up_message_box(paths: &AppPaths, cx: &mut App) {
    let config: sharex_core::settings::ApplicationConfig = sharex_core::settings::load(&paths.application_config_file(), Some(&paths.backup_folder()));
    theme::init_for_message_box(&config.theme_options, cx);
    app_icon::init(config.use_white_share_x_icon);
    sharex_l10n::set_language(&language_code(config.language));
}

/// A launch that forwarded to the running instance and has personal folder errors to show: the message boxes, one after
/// the other, then the process quits. It reads the theme and language from the saved settings and starts nothing else
/// (no folders created, no hotkeys, no tray), and writes nothing.
pub fn show_forwarded_startup_errors(startup: sharex_core::paths::PersonalPathStartup, cx: &mut App) {
    set_up_message_box(&startup.paths, cx);
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    // Closing a box with its caption's close button or Alt+F4 goes through GPUI, as in the app (#1039, #1067).
    message_box::show_startup_errors(startup.errors, |cx| cx.quit(), cx);
}

/// `sharex --crash-report`: the crash report window of a ShareX that crashed, in that ShareX's theme and language
/// (`startup` finds its data folder). The process ends when the window closes.
pub fn show_crash_report(startup: sharex_core::paths::PersonalPathStartup, details: String, log_file: Option<std::path::PathBuf>, cx: &mut App) {
    set_up_message_box(&startup.paths, cx);
    cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
    // Closing it with its caption's close button or Alt+F4 goes through GPUI, as in the app (#1039, #1067).
    error_window::show_crash(details, log_file, cx);
}

/// The rest of `run`, after the start screen: recent colors, hotkeys, tray, the main window and the command line.
fn start(options: StartOptions, silent: bool, cx: &mut App) {
    bind_recent_colors(cx);
    bind_browser_path(cx);
    bind_url_encode_ignore_emoji(cx);
    bind_rotate_by_exif_orientation(cx);
    bind_clipboard_copy_image(cx);
    sharex_ui::numeric::set_decimal_comma(sharex_core::locale::decimal_separator() == ",");
    bind_upload_buffer_size(cx);
    bind_title_and_progress(cx);
    // `RecentManager.InitItems`, before the main window lists its tasks.
    recent_tasks::init(cx);
    if let Some(layer_watcher) = sys::hyprland_layer_rule::start() {
        cx.on_app_quit(move |_| {
            let _keep_until_quit = &layer_watcher;
            async {}
        })
        .detach();
    }
    hotkeys::init(cx);
    // `UpdateHotkeys(..., !StartupOptions.IgnoreHotkeyWarning)`.
    hotkeys::set_warn_on_failure(!options.ignore_hotkey_warning);
    hotkeys::show_failed(cx);
    tasks::set_auto_close(options.auto_close);
    quit_on_stop_signals(cx);
    tray::init(cx);
    // Without a tray icon a silent start would leave no way to reach ShareX.
    if (!silent || !tray::is_active(cx))
        && let Err(e) = main_window::open(cx)
    {
        log::error!("opening the main window failed: {e:#}");
    }
    icon_pack_prompt::show_once_with_main_window(cx);
    // `Program.StartApplicationAsync`: after the main window and the icon pack prompt, before the command line runs.
    startup_log::write_startup_time();
    // The first start offers once to move the C# app's startup entry, Send To, Explorer menus and browser host here
    // (#1764), after the main window opened so the question shows over it.
    cx.defer(csharp_takeover::offer_once);
    // `MouseHighlighterManager.ActivateOnStartup` with the default task settings' options.
    let highlighter = AppState::get(cx).config.default_task_settings.tools().mouse_highlighter_options;
    mouse_highlighter::activate_on_startup(&highlighter, cx);
    // `UpdateWatchFolders`.
    watch_folders::start(cx);
    update_check::auto_check(cx);
    promote_launcher_slot(cx);
    use_command_line_args(&options, cx);
    if AppState::get(cx).config.actions_toolbar_run_at_startup {
        actions_toolbar::show(cx);
    }
    // Windows: the memory ShareX doesn't use is given back once it waits in the tray.
    idle_trim::init(cx);
    // From here on a second launch's arguments run in this instance (`SingleInstanceCommandRouter.MarkReady`).
    start_forwarded_args_loop(FORWARDED_ARGS.1.clone(), cx);
}

/// Says to the launcher that the slot that is running is good, when the launcher started this program.
///
/// The launcher starts a new version in the other slot and waits for it to say that it is healthy. Only when the
/// program has run for a while is the slot promoted: a program that dies at the start is rolled back, and the
/// slot that was running before keeps its place. Without the launcher there are no slots and nothing is said.
fn promote_launcher_slot(cx: &mut App) {
    let Some(root) = std::env::var_os(sharex_updater::sys::SLOT_ROOT_ENV).filter(|value| !value.is_empty()) else {
        return;
    };
    let Some(active_slot) = std::env::var_os(sharex_updater::sys::ACTIVE_SLOT_ENV)
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let root = PathBuf::from(root);
    let executor = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            // Five seconds after the start: the windows are open and the settings are read, so a program that is
            // going to fail has failed by now.
            executor.timer(Duration::from_secs(5)).await;
            if let Some(slot) = mark_slot_healthy(&root, &active_slot) {
                log::info!("the new slot is healthy; the slot {slot:?} is left over");
            }
        })
        .detach();
}

/// Marks the slot that is running as healthy, in the state of the slots.
///
/// Only promotes when the pending slot matches `active_slot` and has been attempted at least once, so a newly
/// staged update in the other slot (with `attempts == 0`) is never prematurely promoted.
fn mark_slot_healthy(root: &Path, active_slot: &str) -> Option<Slot> {
    let store = SlotStore::new(root.to_path_buf());
    let mut state = match store.load() {
        Ok(state) => state,
        Err(error) => {
            log::warn!("the state of the slots could not be read: {error}");
            return None;
        }
    };
    if !state
        .pending
        .as_ref()
        .is_some_and(|pending| pending.slot.directory() == active_slot && pending.attempts > 0)
    {
        return None;
    }
    match store.mark_healthy(&mut state) {
        Ok(slot) => slot,
        Err(error) => {
            log::warn!("the slot that is running was not marked healthy: {error}");
            None
        }
    }
}

/// Flushes `cx.defer` callbacks queued during [`start`] and then handles arguments forwarded by later launches
/// (`SingleInstanceCommandRouter.MarkReady`).
///
/// GPUI runs the `Application::run` launch callback outside an `App::update`, so effects queued there wait for the
/// next update to flush. The app is started through `sharex_ui::run`, which flushes them as the launch callback returns
/// (#1277: left for later, they could run inside an X11 callback that has GPUI's client borrowed). [`start`] can also
/// run later, from the start screen or a startup error box, inside an update. The empty `cx.update` at the start of this
/// foreground task still drains anything left before forwarded arguments are processed, for a launch callback that
/// does not go through `sharex_ui::run`.
fn start_forwarded_args_loop(receiver: async_channel::Receiver<ForwardedLaunch>, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.update(|_| {});
        while let Ok((args, activation_token)) = receiver.recv().await {
            cx.update(|cx| handle_forwarded_args(args, activation_token.as_deref(), cx));
        }
    })
    .detach();
}

/// A second launch: its arguments and the xdg-activation token it got from the compositor (#1427), when it had a valid one.
/// A tuple, not a struct with `Debug`, so the token cannot end up in a log by accident.
type ForwardedLaunch = (Vec<String>, Option<String>);

/// Second launches waiting for the running instance to start up and pick them up.
static FORWARDED_ARGS: std::sync::LazyLock<(async_channel::Sender<ForwardedLaunch>, async_channel::Receiver<ForwardedLaunch>)> =
    std::sync::LazyLock::new(|| async_channel::bounded(32));

/// Hands the command line of a second launch to the running instance. Callable from any thread: the arguments are run on
/// the UI thread once startup is done. Fails when too many are waiting.
///
/// `activation_token` is the token the second launch got from the compositor (Wayland, #1427), already checked by the
/// channel (`sharex_ipc::is_valid_activation_token`), or `None`. A launch with no arguments, which brings the main window
/// forward, passes it to the window; it is not used for anything else and never logged.
pub fn forward_args(args: Vec<String>, activation_token: Option<String>) -> Result<(), String> {
    FORWARDED_ARGS.0.try_send((args, activation_token)).map_err(|_| "ShareX is busy, try again".to_string())
}

/// What the system asks ShareX for while it runs. Files to open are done as a second launch with those arguments is.
pub fn system_requests() -> sharex_ui::launch::Requests {
    fn forward(args: Vec<String>) {
        if let Err(e) = forward_args(args, None) {
            log::warn!("a request of the system was not taken: {e}");
        }
    }
    sharex_ui::launch::Requests { open: |uris| forward(arguments_to_open(&uris)), reopen: || forward(Vec::new()), quit: why_not_quit }
}

/// Why ShareX can't end when the system asks: with unsaved changes in an editor it stays, and asks the user first.
fn why_not_quit(cx: &mut App) -> Option<String> {
    if EXITING.load(std::sync::atomic::Ordering::Relaxed) || !unsaved::any(cx) {
        return None;
    }
    cx.defer(|cx| unsaved::before_closing(cx, exit));
    Some(unsaved::reason().to_string())
}

/// The arguments that open `uris`: custom uploaders and image effects as their file types do on Windows
/// (`-CustomUploader`, `-ImageEffect`), anything else as an upload.
fn arguments_to_open(uris: &[String]) -> Vec<String> {
    let (mut uploads, mut imports) = (Vec::new(), Vec::new());
    for uri in uris {
        let path = sharex_ui::file_uri::file_uri_path(uri).map(|p| p.to_string_lossy().into_owned());
        let argument = path.unwrap_or_else(|| uri.clone());
        match [("sxcu", "-CustomUploader"), ("sxie", "-ImageEffect")].iter().find(|(e, _)| has_extension_ignore_case(&argument, e)) {
            Some((_, command)) => imports.extend([command.to_string(), argument]),
            None => uploads.push(argument),
        }
    }
    uploads.extend(imports);
    uploads
}

/// What the running instance does with a second launch (`ApplicationCommandLine.ExecuteReceivedAsync`): no arguments
/// bring the main window to the front, otherwise the same code path as the start options runs them. Unlike the C# app
/// it does not raise the main window for a job, so `-RectangleRegion` from a key binding does not pop it up first.
fn handle_forwarded_args(args: Vec<String>, activation_token: Option<&str>, cx: &mut App) {
    log::info!("arguments received: {}", startup_log::command_line(args.iter().map(std::ffi::OsString::from)));
    if args.is_empty() {
        if let Err(e) = main_window::show_with_activation_token(activation_token, cx) {
            log::error!("opening the main window failed: {e:#}");
        }
        return;
    }
    use_command_line_args(&StartOptions::parse(args), cx);
}

/// What [`restart`] asked for: 0 nothing, 1 a restart, 2 a restart as administrator.
static RESTART: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// `ApplicationLifecycle.Restart(asAdmin)`: ShareX exits, and starts again once it has (`RestartIfRequested`), the
/// launcher seeing to it after the app is gone ([`take_restart_request`]).
pub fn restart(as_admin: bool, cx: &mut App) {
    RESTART.store(if as_admin { 2 } else { 1 }, std::sync::atomic::Ordering::SeqCst);
    exit(cx);
}

/// Whether [`restart`] ran, and whether as administrator.
pub fn take_restart_request() -> Option<bool> {
    match RESTART.swap(0, std::sync::atomic::Ordering::SeqCst) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// [`exit`] ran: nothing is asked any more.
static EXITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn exit(cx: &mut App) {
    EXITING.store(true, std::sync::atomic::Ordering::Relaxed);
    hotkeys::shutdown(cx);
    mouse_highlighter::stop(cx);
    // The app stops, which runs [`close_sequence`]; `main` writes "ShareX closed." after it.
    cx.quit();
}

/// `ApplicationLifecycle.OnHotkeyHostClosed` and `CloseSequence`, run as the app stops: after Exit, and when the system
/// ends the session (Windows: `WM_ENDSESSION`, which GPUI turns into a shutdown, as `MainForm` runs `CloseSequence`):
/// the running uploads, conversions and exports stop, a screen recording is finished and the settings are saved.
fn close_sequence(cx: &mut App) {
    log::info!("ShareX closing.");
    // Told first and waited for last: the settings are saved while the recording is written out.
    let recording = screen_recording::manager::stop_for_exit(cx);
    sharex_media::save::stop_all();
    upload::stop_all(cx);
    sharex_photo_editor_ui::save_open_settings(cx);
    sharex_editor::save_open_options(cx);
    sharex_history_ui::save_open_settings(cx);
    ocr_window::save_open_windows(cx);
    AppState::get_mut(cx).save();
    if let Some(recording) = recording {
        recording.finish();
    }
    sharex_media::save::wait_until_stopped();
    tasks::finish_history_writes();
    sharex_core::clipboard::hand_over();
}

/// `ApplicationLifecycle.ForceClose`: Exit from the menus, the Exit ShareX hotkey and closing the main window with no
/// tray icon. While a screen recording is active ShareX stays open and asks whether to abort the recording instead. It asks
/// about unsaved changes in the editors too, which the C# app loses.
pub fn force_close(cx: &mut App) {
    if screen_recording::manager::is_recording_active(cx) {
        message_box::show(recording_active_box(), None, |result, _, cx| {
            if result == message_box::DialogResult::Yes {
                screen_recording::manager::abort_recording(cx);
            }
        }, cx);
        return;
    }
    unsaved::before_closing(cx, exit);
}

/// The question [`force_close`] asks while a screen recording is active.
fn recording_active_box() -> message_box::MessageBox {
    use message_box::{Buttons, Icon, MessageBox};
    use sharex_l10n::{main as m, tr};
    MessageBox::new(tr(m::ShareXCannotBeClosedWhileScreenRecordingIsActive), "ShareX", Buttons::YesNo).icon(Icon::Warning)
}

/// A stop signal quits as Exit does: the settings are saved and the global hotkeys removed.
#[cfg(unix)]
fn quit_on_stop_signals(cx: &mut App) {
    let Some(stop) = sys::quit_signals::watch() else { return };
    cx.spawn(async move |cx| {
        if stop.recv().await.is_ok() {
            cx.update(exit);
        }
    })
    .detach();
}

#[cfg(not(unix))]
fn quit_on_stop_signals(_: &mut App) {}

/// The RESX culture of a `SupportedLanguage` (`LanguageHelper.GetCultureName`).
pub(crate) fn language_code(language: sharex_core::SupportedLanguage) -> String {
    use sharex_core::SupportedLanguage::*;
    match language {
        Automatic => return sys::system_language(),
        Arabic => "ar-YE",
        Czech => "cs",
        Danish => "da",
        Dutch => "nl-NL",
        English => "en",
        French => "fr",
        German => "de",
        Hebrew => "he-IL",
        Hindi => "hi",
        Hungarian => "hu",
        Indonesian => "id-ID",
        Italian => "it-IT",
        Japanese => "ja-JP",
        Korean => "ko-KR",
        MexicanSpanish => "es-MX",
        Persian => "fa-IR",
        Polish => "pl",
        Portuguese => "pt-PT",
        PortugueseBrazil => "pt-BR",
        Romanian => "ro",
        Russian => "ru",
        SimplifiedChinese => "zh-CN",
        Spanish => "es",
        Swedish => "sv",
        Thai => "th",
        TraditionalChinese => "zh-TW",
        Turkish => "tr",
        Ukrainian => "uk",
        Vietnamese => "vi-VN",
    }
    .to_string()
}

/// Starts the color pickers with an empty recent-colors list (`EditorRecentColors.Colors = new()`) and lets their
/// screen color picker button pick from the frozen screen. Saved recent colors are bound in [`bind_recent_colors`]
/// once the start screen has closed (`ApplicationSettingsRuntime.InitializeAsync`), so start-screen picks stay
/// temporary while the start screen is open.
fn init_screen_color_picker(cx: &mut App) {
    use sharex_ui::color_picker::{RecentColors, ScreenColorPickerHook};
    cx.set_global(RecentColors::default());
    cx.set_global(ScreenColorPickerHook(std::rc::Rc::new(|done, cx| crate::screen_color_picker::pick_for_color_picker(cx, done))));
}

/// Shares `ApplicationConfig.RecentColors` with the color pickers (`ApplicationSettingsRuntime.InitializeAsync`),
/// replacing any temporary list used while the start screen was open.
fn bind_recent_colors(cx: &mut App) {
    use sharex_ui::color_picker::RecentColors;
    load_recent_colors(cx);
    cx.observe_global::<RecentColors>(|cx| {
        let colors = cx.global::<RecentColors>().0.iter().map(|c| sharex_core::drawing::DColor(*c)).collect();
        AppState::get_mut(cx).config.recent_colors = colors;
    })
    .detach();
}

/// Gives the color pickers the recent colors in the settings.
pub(crate) fn load_recent_colors(cx: &mut App) {
    let colors = sharex_ui::color_picker::RecentColors::from_saved(AppState::get(cx).config.recent_colors.iter().map(|c| c.0));
    cx.set_global(colors);
}

/// Gives a setting to the crate that uses it: runs `apply` now and whenever the settings change.
fn apply_setting(cx: &mut App, apply: impl Fn(&App) + 'static) {
    apply(cx);
    cx.observe_global::<AppState>(move |cx| apply(cx)).detach();
}

/// `HelpersOptions.BrowserPath = settings.BrowserPath` (`ApplicationSettingsRuntime.ApplyCore`): links open in the
/// chosen browser, from now on and whenever the setting changes.
fn bind_browser_path(cx: &mut App) {
    apply_setting(cx, |cx| sharex_core::shell::set_browser_path(AppState::get(cx).config.browser_path.as_deref().unwrap_or("")));
}

/// `HelpersOptions.URLEncodeIgnoreEmoji = settings.URLEncodeIgnoreEmoji` (`ApplicationSettingsRuntime.ApplyCore`):
/// the Amazon S3 and Google Cloud Storage URLs keep emoji as they are, from now on and whenever the setting changes.
fn bind_url_encode_ignore_emoji(cx: &mut App) {
    apply_setting(cx, |cx| sharex_uploaders::url::set_url_encode_ignore_emoji(AppState::get(cx).config.other_bool("URLEncodeIgnoreEmoji", true)));
}

/// `HelpersOptions.RotateImageByExifOrientationData = settings.RotateImageByExifOrientationData`
/// (`ApplicationSettingsRuntime.ApplyCore`): loaded images are turned as their EXIF orientation says, from now on and
/// whenever the setting changes.
fn bind_rotate_by_exif_orientation(cx: &mut App) {
    apply_setting(cx, |cx| sharex_imaging::set_rotate_by_exif_orientation(AppState::get(cx).config.other_bool("RotateImageByExifOrientationData", true)));
}

/// `HelpersOptions.UseAlternativeClipboardCopyImage` and `DefaultCopyImageFillBackground`
/// (`ApplicationSettingsRuntime.ApplyCore`): how a copied image goes on the clipboard, from now on and whenever the
/// settings change.
fn bind_clipboard_copy_image(cx: &mut App) {
    apply_setting(cx, |cx| {
        let config = &AppState::get(cx).config;
        sharex_core::clipboard::set_copy_image_options(
            config.other_bool("UseAlternativeClipboardCopyImage", false),
            config.other_bool("DefaultClipboardCopyImageFillBackground", true),
        );
    });
}

/// `uploader.BufferSize = 2^BufferSizePower KiB` (`WorkerTask.UploadData`): how much an upload writes at a time, from
/// now on and whenever the setting changes.
fn bind_upload_buffer_size(cx: &mut App) {
    apply_setting(cx, |cx| sharex_uploaders::http::set_buffer_size_power(AppState::get(cx).config.buffer_size_power));
}

/// `ShareXResources.UseWhiteIcon = settings.UseWhiteShareXIcon` (`MainForm.ApplyIconSetting`): every window's frame and
/// title bar, the taskbar, the tray and the notifications show the white icon, from now on and whenever the setting
/// changes (`ApplicationSettingsRuntime.UpdateTrayIcon`). [`app_icon`] is the one place they take it from.
fn bind_white_icon(cx: &mut App) {
    app_icon::init(AppState::get(cx).config.use_white_share_x_icon);
    cx.observe_global::<AppState>(|cx| {
        if app_icon::set_use_white_icon(AppState::get(cx).config.use_white_share_x_icon) {
            tray::refresh_icon(cx);
            cx.refresh_windows();
        }
    })
    .detach();
}

/// `MainWindowIntegration.SetTitle(ApplicationInfo.Title)` (`ApplicationSettingsRuntime.ApplyCore`): turning
/// developer mode on or off shows or hides the build in the main window's title and the tray icon's tooltip. The upload
/// progress on the tray icon and the taskbar button comes and goes with its settings too.
fn bind_title_and_progress(cx: &mut App) {
    let settings = |cx: &App| {
        let config = &AppState::get(cx).config;
        (config.dev_mode, config.tray_icon_progress_enabled, config.taskbar_progress_enabled)
    };
    let shown = std::cell::Cell::new(settings(cx));
    cx.observe_global::<AppState>(move |cx| {
        let now = settings(cx);
        if shown.replace(now) != now {
            progress_ui::update(cx);
        }
    })
    .detach();
}

/// Applies the language setting to the UI strings.
pub fn apply_language(cx: &mut App) {
    let code = language_code(AppState::get(cx).config.language);
    let selected = sharex_l10n::set_language(&code);
    log::info!("language: {selected}");
    // The macOS Edit menu, in the new language (#1521).
    sharex_ui::edit_menu::set(cx);
    cx.refresh_windows();
}

/// Applies the theme settings (dark or light, accent, icon pack, following the system's) to every window.
pub fn apply_theme(cx: &mut App) {
    theme::apply(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::input_key::InputKey;
    use sharex_core::settings::HotkeySettings;
    use crate::test_support::temp_dir;

    #[test]
    fn exit_during_a_recording_asks_whether_to_abort_it() {
        let mb = recording_active_box();
        assert_eq!(mb.text, "ShareX cannot be closed while screen recording is active.

Do you want to abort the active screen recording?");
        assert_eq!((mb.caption.as_str(), mb.buttons, mb.icon), ("ShareX", message_box::Buttons::YesNo, message_box::Icon::Warning));
    }

    fn sandbox_state(dir: &Path) -> AppState {
        AppState::load(AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true })
    }

    #[test]
    fn a_missing_hotkey_file_is_an_error_naming_it() {
        let dir = temp_dir("hotkey-file");
        let file = dir.join("shot.png");
        std::fs::write(&file, b"png").unwrap();
        let existing = file.to_string_lossy().into_owned();
        let missing = dir.join("gone.png").to_string_lossy().into_owned();

        assert_eq!(cli_hotkey_file(None, resolve_cli_file_path), CliHotkeyFile::None);
        assert_eq!(cli_hotkey_file(Some(""), resolve_cli_file_path), CliHotkeyFile::None);
        assert_eq!(cli_hotkey_file(Some(&existing), resolve_cli_file_path), CliHotkeyFile::Found(file.clone()));
        assert_eq!(cli_hotkey_file(Some(&missing), resolve_cli_file_path), CliHotkeyFile::Missing(missing_file_text(&missing)));
        // A folder is not a file (`File.Exists`).
        let folder = dir.to_string_lossy().into_owned();
        assert_eq!(cli_hotkey_file(Some(&folder), resolve_cli_file_path), CliHotkeyFile::Missing(missing_file_text(&folder)));
    }

    /// The uploads of the positional arguments, as `use_command_line_args` runs them.
    fn uploads(opts: &StartOptions) -> Vec<CliUpload> {
        opts.commands.iter().filter(|c| !c.is_command).filter_map(|c| positional_upload(&c.command)).collect()
    }

    /// The parameters given to each `-<name>` command.
    fn parameters(opts: &StartOptions, name: &str) -> Vec<String> {
        opts.commands.iter().filter(|c| c.is_command && c.check_command(name)).filter_map(|c| c.parameter.clone()).collect()
    }

    /// Files opened with ShareX on macOS: uploads first, so that none is taken for a command's parameter.
    #[test]
    fn opened_files_become_the_arguments_windows_passes() {
        let open = |uris: &[&str]| arguments_to_open(&uris.iter().map(|u| u.to_string()).collect::<Vec<_>>());
        assert_eq!(open(&["file:///Users/me/a%20b.png"]), ["/Users/me/a b.png"]);
        let args = open(&["file:///tmp/My%20host.SXCU", "file:///tmp/a.png", "file:///tmp/b.sxie", "https://example.com/c.png"]);
        assert_eq!(args, ["/tmp/a.png", "https://example.com/c.png", "-CustomUploader", "/tmp/My host.SXCU", "-ImageEffect", "/tmp/b.sxie"]);
        let commands: Vec<_> = StartOptions::parse(args).commands.into_iter().map(|c| (c.command, c.parameter.is_some())).collect();
        let expected = [("/tmp/a.png", false), ("https://example.com/c.png", false), ("CustomUploader", true), ("ImageEffect", true)];
        assert_eq!(commands, expected.map(|(c, p)| (c.to_string(), p)));
    }

    #[test]
    fn parse_silent_and_positional_files_and_urls() {
        let dir = temp_dir("positional");
        let file = dir.join("shot.png");
        let sub = dir.join("folder");
        std::fs::write(&file, b"png").unwrap();
        std::fs::create_dir_all(&sub).unwrap();

        let opts = StartOptions::parse(vec![
            "-silent".into(),
            file.to_string_lossy().into_owned(),
            sub.to_string_lossy().into_owned(),
            "https://example.com/pic.png".into(),
            "http://example.org/doc?a=1".into(),
            "ftp://example.com/ignored.zip".into(),
            dir.join("missing.png").to_string_lossy().into_owned(),
        ]);

        assert!(opts.silent);
        assert_eq!(
            uploads(&opts),
            vec![
                CliUpload::Path(file.clone()),
                CliUpload::Path(sub),
                CliUpload::Url("https://example.com/pic.png".into()),
                CliUpload::Url("http://example.org/doc?a=1".into()),
            ]
        );

        let slash = StartOptions::parse(vec!["/s".into()]);
        assert!(slash.silent);
        assert!(!slash.ignore_hotkey_warning);
        assert!(StartOptions::parse(vec!["-NoHotkeys".into()]).ignore_hotkey_warning);
        assert!(StartOptions::parse(vec!["/nohotkeys".into()]).ignore_hotkey_warning);
        let auto_close = StartOptions::parse(vec!["-AutoClose".into(), "-PrintScreen".into()]);
        assert!(auto_close.auto_close && auto_close.commands[1].check_command("PrintScreen"));
        assert!(!slash.auto_close);
        // Like the other flags, `-AutoClose` takes no value: the URL after it is uploaded, not dropped as its parameter.
        let auto_close_url = StartOptions::parse(vec!["-AutoClose".into(), "https://example.com/a.png".into()]);
        assert!(auto_close_url.auto_close);
        assert_eq!(uploads(&auto_close_url), [CliUpload::Url("https://example.com/a.png".into())]);

        let double_dash = StartOptions::parse(vec![
            "--silent".into(),
            "--portable".into(),
            "-multi".into(),
            "-m".into(),
            "--".into(),
            file.to_string_lossy().into_owned(),
        ]);
        assert!(double_dash.silent);
        assert_eq!(uploads(&double_dash), vec![CliUpload::Path(file)]);
    }

    #[test]
    fn parse_task_workflow_custom_uploader_image_effect_and_native_messaging() {
        let opts = StartOptions::parse(vec![
            "-task".into(),
            "S3 Upload".into(),
            "-task".into(),
            "Second Ignored".into(),
            "-workflow".into(),
            "Capture Region".into(),
            "-CustomUploader".into(),
            "my.SXCU".into(),
            "-CustomUploader".into(),
            "not_sxcu.json".into(),
            "-ImageEffect".into(),
            "blur.sxie".into(),
            "-NativeMessagingInput".into(),
            "payload.JSON".into(),
        ]);

        assert_eq!(parameters(&opts, "task"), ["S3 Upload", "Second Ignored"]);
        assert_eq!(parameters(&opts, "workflow"), ["Capture Region"]);
        assert_eq!(parameters(&opts, "CustomUploader"), ["my.SXCU", "not_sxcu.json"]);
        assert_eq!(parameters(&opts, "ImageEffect"), ["blur.sxie"]);
        assert_eq!(parameters(&opts, "NativeMessagingInput"), ["payload.JSON"]);
        assert!(uploads(&opts).is_empty());
    }

    #[test]
    fn parse_hotkey_with_and_without_file_parameter() {
        let dir = temp_dir("hotkey-file");
        let existing = dir.join("pic.png");
        let missing = dir.join("missing.png");
        std::fs::write(&existing, b"data").unwrap();

        let no_param = StartOptions::parse(vec!["-RectangleRegion".into()]);
        assert_eq!(no_param.commands, [CliCommand { command: "RectangleRegion".into(), parameter: None, is_command: true }]);

        let existing_text = existing.to_string_lossy().into_owned();
        let with_file = StartOptions::parse(vec!["-FileUpload".into(), existing_text.clone(), "-ImageEditor".into(), existing_text.clone()]);
        assert_eq!(parameters(&with_file, "FileUpload"), [existing_text.as_str()]);
        assert_eq!(parameters(&with_file, "ImageEditor"), [existing_text.as_str()]);
        assert!(uploads(&with_file).is_empty());
        assert_eq!(cli_hotkey_file(Some(&existing_text), resolve_cli_file_path), CliHotkeyFile::Found(existing.clone()));

        let missing_text = missing.to_string_lossy().into_owned();
        let with_missing = StartOptions::parse(vec!["-FileUpload".into(), missing_text.clone()]);
        assert_eq!(parameters(&with_missing, "FileUpload"), [missing_text.as_str()]);
        assert_eq!(cli_hotkey_file(Some(&missing_text), resolve_cli_file_path), CliHotkeyFile::Missing(missing_file_text(&missing_text)));
    }

    #[test]
    fn find_cli_task_and_workflow_resolution() {
        let dir = temp_dir("resolve");
        let mut state = sandbox_state(&dir);
        state.config.default_task_settings.file_destination = "Dropbox".into();
        state.config.default_task_settings.image_destination = "Imgur".into();

        // A task-only hotkey (`HotkeyType::None`) can still be selected with `-task`,
        // while `-workflow` requires `job != HotkeyType::None`.
        let mut task_only = HotkeySettings::new(HotkeyType::None, InputKey::NONE);
        task_only.task_settings.description = "Custom Bucket".into();
        task_only.task_settings.use_default_destinations = false;
        task_only.task_settings.file_destination = "AmazonS3".into();

        let mut workflow_hk = HotkeySettings::new(HotkeyType::RectangleRegion, InputKey::NONE);
        workflow_hk.task_settings.description = "Snap & S3".into();
        workflow_hk.task_settings.use_default_destinations = false;
        workflow_hk.task_settings.image_destination = "AmazonS3".into();

        state.hotkeys.hotkeys = vec![task_only, workflow_hk];

        let opts = StartOptions::parse(vec!["-task".into(), "Custom Bucket".into()]);
        let resolved = find_cli_task(&opts.commands, &state).expect("task should match");
        assert_eq!(resolved.file_destination, "AmazonS3");
        // Unmodified sections inherit from `default_task_settings`.
        assert!(resolved.general_settings.is_some());

        // An empty `-task` before `-task <name>` must be skipped, matching `FirstOrDefault` in C#.
        let repeated_task = StartOptions::parse(vec!["-task".into(), "-task".into(), "Custom Bucket".into()]);
        let repeated_resolved = find_cli_task(&repeated_task.commands, &state).expect("second -task should resolve");
        assert_eq!(repeated_resolved.file_destination, "AmazonS3");

        let wf_opts = StartOptions::parse(vec!["-task".into(), "Snap & S3".into()]);
        let wf_resolved = find_cli_task(&wf_opts.commands, &state).expect("workflow task should match");
        assert_eq!(wf_resolved.image_destination, "AmazonS3");

        let missing_opts = StartOptions::parse(vec!["-task".into(), "Does Not Exist".into()]);
        assert!(find_cli_task(&missing_opts.commands, &state).is_none());

        // `find_cli_workflow` skips `HotkeyType::None` and returns workflows with a real job.
        assert!(find_cli_workflow("Custom Bucket", &state).is_none());
        let wf = find_cli_workflow("Snap & S3", &state).expect("workflow should match");
        assert_eq!(wf.job, HotkeyType::RectangleRegion);
        assert_eq!(wf.image_destination, "AmazonS3");
    }

    #[test]
    fn import_custom_uploader_updates_destinations_and_saves() {
        let dir = temp_dir("sxcu-import");
        let mut state = AppState::load(AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false });
        state.paths.create_folders(&state.screenshots_folder());

        // Pre-populate one uploader so the imported index is 1.
        state.uploaders.custom_uploaders_list.push(CustomUploaderItem::new());

        let sxcu_path = dir.join("multi.sxcu");
        let sxcu_json = r#"{
  "Version": "15.0.0",
  "Name": "MultiCustom",
  "DestinationType": "ImageUploader, TextUploader, FileUploader, URLShortener, URLSharingService",
  "RequestMethod": "POST",
  "RequestURL": "https://example.com/upload",
  "Body": "MultipartFormData",
  "FileFormName": "file",
  "URL": "{json:url}"
}"#;
        std::fs::write(&sxcu_path, sxcu_json).unwrap();

        let idx = import_custom_uploader_into_state(&sxcu_path, &mut state).unwrap();
        assert_eq!(idx, 1);
        assert_eq!(state.uploaders.custom_uploaders_list.len(), 2);
        assert_eq!(state.uploaders.custom_uploaders_list[1].name, "MultiCustom");
        assert_eq!(state.uploaders.custom_image_uploader_selected, 1);
        assert_eq!(state.uploaders.custom_text_uploader_selected, 1);
        assert_eq!(state.uploaders.custom_file_uploader_selected, 1);
        assert_eq!(state.uploaders.custom_url_shortener_selected, 1);
        assert_eq!(state.uploaders.custom_url_sharing_service_selected, 1);
        assert_eq!(state.config.default_task_settings.image_destination, "CustomImageUploader");
        assert_eq!(state.config.default_task_settings.text_destination, "CustomTextUploader");
        assert_eq!(state.config.default_task_settings.file_destination, "CustomFileUploader");
        assert_eq!(state.config.default_task_settings.url_shortener_destination, "CustomURLShortener");
        assert_eq!(state.config.default_task_settings.url_sharing_service_destination, "CustomURLSharingService");

        // Verify settings were saved to disk and reload cleanly.
        let reloaded = AppState::load(AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false });
        assert_eq!(reloaded.uploaders.custom_uploaders_list.len(), 2);
        assert_eq!(reloaded.uploaders.custom_image_uploader_selected, 1);
        assert_eq!(reloaded.config.default_task_settings.image_destination, "CustomImageUploader");

        // DestinationType::None appends without overwriting active selections/destinations.
        let none_path = dir.join("none.sxcu");
        std::fs::write(
            &none_path,
            r#"{"Version":"15.0.0","Name":"Inactive","RequestURL":"https://example.com/idle"}"#,
        )
        .unwrap();
        let idx2 = import_custom_uploader_into_state(&none_path, &mut state).unwrap();
        assert_eq!(idx2, 2);
        assert_eq!(state.uploaders.custom_image_uploader_selected, 1);
        assert_eq!(state.config.default_task_settings.image_destination, "CustomImageUploader");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_import_question_names_the_upload_host() {
        let label = |name: &str, request_url: &str| {
            custom_uploader_import_label(&CustomUploaderItem { name: name.into(), request_url: request_url.into(), ..Default::default() })
        };
        assert_eq!(label("My uploader", "https://upload.example.com/api/upload?key=1"), "My uploader (upload.example.com)");
        assert_eq!(label("My uploader", "https://user:secret@upload.example.com:8443/"), "My uploader (upload.example.com:8443)");
        assert_eq!(label("My uploader", "upload.example.com/api"), "My uploader (upload.example.com)");
        // A templated host is shown as it is written.
        assert_eq!(label("My uploader", "https://{json:servers[0]}.example.com/upload"), "My uploader ({json:servers[0]}.example.com)");
        // The name already is the host.
        assert_eq!(label("Upload.Example.com", "https://upload.example.com/"), "Upload.Example.com");
        // A name that only looks like a host still gets the real one.
        assert_eq!(label("example.com", "https://example.co/"), "example.com (example.co)");
        // No name: the name is made from the URL already (`ToString`).
        assert_eq!(label("", "https://www.example.com/upload"), "example.com");
        assert_eq!(label("", ""), "Name");
        // No host to show.
        assert_eq!(label("My uploader", ""), "My uploader");
        assert_eq!(label("My uploader", "https:///upload"), "My uploader");
        assert_eq!(label("My uploader", "  {input}  "), "My uploader ({input})");
        // Characters that would hide or reorder the host are dropped.
        assert_eq!(label("My uploader", "https://exa\u{202E}mple.com\r\n/"), "My uploader (example.com)");
    }

    #[test]
    fn the_import_question_names_the_destinations() {
        use CustomUploaderDestinationType as D;
        use sharex_l10n::{main as m, tr};
        assert_eq!(custom_uploader_destinations_text(D::ImageUploader), Some(tr(m::TaskHelpers_DestinationImages).to_string()));
        assert_eq!(custom_uploader_destinations_text(D::ImageUploader | D::FileUploader | D::URLShortener | D::URLSharingService), Some([m::TaskHelpers_DestinationImages, m::TaskHelpers_DestinationFiles, m::TaskHelpers_DestinationUrls].map(tr).join("/")));
        assert_eq!(custom_uploader_destinations_text(D::None), None);
    }

    #[test]
    fn each_extension_message_starts_the_csharp_job() {
        use NativeMessagingJob as J;
        let job = |json: &str| native_messaging_job(NativeMessagingInput::from_json(json).unwrap());
        assert_eq!(job(r#"{"Action":1,"URL":"data:image/png;base64,AAAA"}"#), Some(J::UploadImage("data:image/png;base64,AAAA".into())));
        assert_eq!(job(r#"{"Action":2,"URL":"https://example.com/v.mp4"}"#), Some(J::DownloadAndUpload("https://example.com/v.mp4".into())));
        assert_eq!(job(r#"{"Action":3,"URL":"https://example.com/a.mp3"}"#), Some(J::DownloadAndUpload("https://example.com/a.mp3".into())));
        assert_eq!(job(r#"{"Action":4,"Text":"hello","URL":"https://example.com"}"#), Some(J::UploadText("hello".into())));
        assert_eq!(job(r#"{"Action":5,"URL":"https://example.com/long"}"#), Some(J::ShortenUrl("https://example.com/long".into())));
        // No action (older extensions): the URL first, else the text.
        assert_eq!(job(r#"{"URL":"https://example.com/p.png","Text":"t"}"#), Some(J::DownloadAndUpload("https://example.com/p.png".into())));
        assert_eq!(job(r#"{"Text":"only text"}"#), Some(J::UploadText("only text".into())));
        // An action without the field it needs starts nothing.
        assert_eq!(job(r#"{"Action":1,"Text":"t"}"#), None);
        assert_eq!(job(r#"{"Action":4,"URL":"https://example.com"}"#), None);
        assert_eq!(job(r#"{"Action":5}"#), None);
        assert_eq!(job("{}"), None);
        // The host's file starts with a byte order mark.
        assert_eq!(job("\u{feff}{\"Action\":4,\"Text\":\"x\"}"), Some(J::UploadText("x".into())));
    }

    #[test]
    fn only_the_browser_hosts_own_message_files_are_deleted() {
        let temp = temp_dir("native-messaging");
        let other = temp_dir("native-messaging-other");
        let host_file = |dir: &Path, name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "{}").unwrap();
            path
        };
        assert!(is_host_message_file(&host_file(&temp, "sharex-native-messaging-4242-18a2b3c4d5e6f-0.json"), &temp));
        assert!(is_host_message_file(&host_file(&temp, "sharex-native-messaging-1-0-99.json"), &temp));
        // The same file reached through `..` is still the temp folder's.
        assert!(is_host_message_file(&other.join("..").join(temp.file_name().unwrap()).join("sharex-native-messaging-1-0-99.json"), &temp));
        // The host's name in another folder, or in a folder below the temp folder.
        assert!(!is_host_message_file(&host_file(&other, "sharex-native-messaging-4242-18a2b3c4d5e6f-0.json"), &temp));
        let below = temp.join("below");
        std::fs::create_dir_all(&below).unwrap();
        assert!(!is_host_message_file(&host_file(&below, "sharex-native-messaging-1-0-0.json"), &temp));
        // Other names in the temp folder.
        for name in ["input.json", "sharex-native-messaging-.json", "sharex-native-messaging-1-0.json", "sharex-native-messaging-1-xyz-0.json", "sharex-native-messaging-1-0-0-0.json", "sharex-native-messaging-1-0-0.json.json", "sharex-native-messaging-1-0-0.txt"] {
            assert!(!is_host_message_file(&host_file(&temp, name), &temp), "{name}");
        }
    }

    #[test]
    fn parse_native_messaging_input_variants() {
        let str_action = NativeMessagingInput::from_json(
            r#"{"Action":"UploadImage","URL":"https://example.com/a.png","Text":null,"Title":"Pic"}"#,
        )
        .unwrap();
        assert_eq!(str_action.action, NativeMessagingAction::UploadImage);
        assert_eq!(str_action.url, "https://example.com/a.png");
        assert_eq!(str_action.text, "");
        assert_eq!(str_action.title, "Pic");

        let num_action = NativeMessagingInput::from_json(
            "\u{feff}{\"Action\":4,\"Text\":\"hello world\"}",
        )
        .unwrap();
        assert_eq!(num_action.action, NativeMessagingAction::UploadText);
        assert_eq!(num_action.text, "hello world");
        assert_eq!(num_action.url, "");

        let shorten = NativeMessagingInput::from_json(r#"{"Action":"shortenurl","URL":"https://example.com"}"#).unwrap();
        assert_eq!(shorten.action, NativeMessagingAction::ShortenURL);
        assert_eq!(shorten.url, "https://example.com");
    }

    #[test]
    fn startup_loop_flushes_deferred_effects_without_an_open_window() {
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        let ran_without_flush = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ran_without_flush.clone();
        gpui::Application::with_platform(platform).run(move |cx| {
            cx.defer(move |_| flag.set(true));
        });
        assert!(!ran_without_flush.get(), "GPUI does not flush launch-callback effects without an update");

        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        let ran_with_flush = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ran_with_flush.clone();
        gpui::Application::with_platform(platform).run(move |cx| {
            let (_tx, rx) = async_channel::bounded(1);
            cx.defer(move |_| flag.set(true));
            start_forwarded_args_loop(rx, cx);
        });
        assert!(ran_with_flush.get());
    }

    #[test]
    fn silent_startup_opens_the_photo_editor_without_main_window() {
        // `-PixelEditor` opens nothing: the Rust app has no Pixel editor.
        for (flag, expected_title) in [("-PhotoEditor", Some("ShareX - Photo editor")), ("-PixelEditor", None)] {
            let dir = temp_dir(format!("silent-startup-{}", flag.trim_start_matches('-')));
            let state = sandbox_state(&dir);
            let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
            let options = StartOptions::parse(vec!["-silent".into(), flag.into()]);
            assert!(options.silent);

            gpui::Application::with_platform(platform).run(move |cx| {
                cx.set_global(state);
                apply_language(cx);
                let (_tx, rx) = async_channel::bounded(1);
                use_command_line_args(&options, cx);
                start_forwarded_args_loop(rx, cx);
            });

            assert_eq!(opened_titles.borrow().as_slice(), expected_title.as_slice(), "silent startup with {flag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// `-silent -PhotoEditor` at start-up reads the displays to place its window; started through `sharex_ui::launch`,
    /// it does that before the platform's first callback, which on X11 runs with GPUI's client borrowed (#1277).
    #[test]
    fn the_startup_editor_opens_before_a_borrowed_platform_callback() {
        for flushed in [false, true] {
            let dir = temp_dir(format!("borrowed-callback-{flushed}"));
            let state = sandbox_state(&dir);
            let (platform, opened_titles, borrowed) = crate::sys::test_platform::SilentStartupPlatform::with_borrowed_callback();
            let application = gpui::Application::with_platform(platform);
            // Stands for GPUI's window callback, which runs an update and so flushes whatever effects wait.
            application.on_reopen(sharex_ui::launch::flush_effects);
            let options = StartOptions::parse(vec!["-silent".into(), "-PhotoEditor".into()]);
            let launch = move |cx: &mut App| {
                cx.set_global(state);
                apply_language(cx);
                let (_tx, rx) = async_channel::bounded(1);
                use_command_line_args(&options, cx);
                start_forwarded_args_loop(rx, cx);
            };
            if flushed {
                sharex_ui::launch::run_on(application, launch);
                assert_eq!(borrowed.borrow().as_slice(), &[] as &[&str]);
            } else {
                // How GPUI runs a launch callback by itself: the editor waits for the borrowed callback, but GPUI
                // Fast opens its window from a task, after the callback, never inside it.
                application.run(launch);
                assert!(!borrowed.borrow().contains(&"open_window"), "{:?}", borrowed.borrow());
            }
            assert_eq!(opened_titles.borrow().as_slice(), &["ShareX - Photo editor"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A second launch with no arguments brings the main window forward, and the activation token it sent comes along to
    /// `main_window::show_with_activation_token` as it was, or as nothing; a launch with arguments does not use it (#1427).
    #[test]
    fn a_forwarded_launch_with_no_arguments_passes_its_activation_token_to_the_main_window() {
        let dir = temp_dir("forwarded-activation-token");
        let state = sandbox_state(&dir);
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        let (tx, rx) = async_channel::bounded(8);
        main_window::SHOWN_WITH_TOKEN.with_borrow_mut(Vec::clear);
        tx.try_send((vec![], Some("xdg-token_1".into()))).unwrap();
        tx.try_send((vec![], None)).unwrap();
        tx.try_send((vec!["-silent".into(), "-PhotoEditor".into()], Some("unused".into()))).unwrap();
        tx.try_send((vec![], Some("xdg-token_2".into()))).unwrap();
        drop(tx);

        gpui::Application::with_platform(platform).run(move |cx| {
            cx.set_global(state);
            apply_language(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            start_forwarded_args_loop(rx, cx);
        });

        let shown = main_window::SHOWN_WITH_TOKEN.with_borrow(Clone::clone);
        assert_eq!(shown, vec![Some("xdg-token_1".to_string()), None, Some("xdg-token_2".to_string())]);
    }

    #[test]
    fn forwarded_cli_args_open_the_photo_editor_without_main_window() {
        let dir = temp_dir("silent-forwarded-editors");
        let state = sandbox_state(&dir);
        let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
        let (tx, rx) = async_channel::bounded(4);
        tx.try_send((vec!["-silent".into(), "-PhotoEditor".into()], None)).unwrap();
        // The Rust app has no Pixel editor: `-PixelEditor` opens nothing, and not the main window either.
        tx.try_send((vec!["-silent".into(), "-PixelEditor".into()], Some("a-token".into()))).unwrap();
        drop(tx);

        gpui::Application::with_platform(platform).run(move |cx| {
            cx.set_global(state);
            apply_language(cx);
            start_forwarded_args_loop(rx, cx);
        });

        assert_eq!(opened_titles.borrow().as_slice(), &["ShareX - Photo editor"]);
    }
}
