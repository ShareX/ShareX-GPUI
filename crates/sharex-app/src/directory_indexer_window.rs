//! The Directory indexer window (`ShareX.Tools/Tools/DirectoryIndexer/DirectoryIndexerWindow.axaml` and
//! `DirectoryIndexerViewModel`): the folder with Browse and Generate output at the top, the index options and the
//! options of the selected output format on the left, the generated output on the right, and Save as and Upload
//! below. The indexing itself is `sharex_tools::directory_indexer`.
//!
//! `TaskHelpers.OpenDirectoryIndexer` opens it from the Tools grid with the default task settings; the settings it
//! edits are their `ToolsSettings.IndexerSettings`, and Upload starts a text upload task with the output format's
//! extension. `UploadManager.IndexFolder` (the `IndexFolder` hotkey and `ClipboardUploadAutoIndexFolder`) indexes
//! and uploads without the window, with the same settings.
//!
//! Small differences from legacy, both fixes of races the C# window has:
//! - Save as and Upload use the format the shown output was generated in. Legacy reads the selected format, which a
//!   change made while indexing has already moved on, so an HTML index could be saved as `.txt`.
//! - Changing the format while indexing runs indexes again when it finishes. Legacy skips the re-index then (it is
//!   busy), so the output shown no longer matches the format selected.

use sharex_core::files::file_name;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, Animation, AnimationExt, App, AppContext, ClickEvent,
    Context, Entity, ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use serde_json::{Map, Value};
use sharex_core::settings::{TaskSettings, TaskSettingsTools};
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_theme::Palette;
use sharex_tools::directory_indexer::{self as indexer, IndexerOutput, IndexerSettings};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, flyout::dismiss_layer, form, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

/// The key of the indexer settings in `TaskSettingsTools` (`ToolsSettings.IndexerSettings`).
const SETTINGS_KEY: &str = "IndexerSettings";

/// `NumericUpDown Minimum="0" Maximum="1000"` for the maximum depth.
pub const MAX_DEPTH: i32 = 1000;

/// `TaskHelpers.OpenDirectoryIndexer`: opens the window with the default task settings, whose indexer settings it
/// edits.
pub fn show(cx: &mut App) {
    let task = AppState::get(cx).default_task_settings();
    // Width 980, Height 680, MinWidth 820, MinHeight 580, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(980.0), px(680.0)), cx);
    let title = SharedString::from(tr(s::DirectoryIndexerWindow_ShareX_Directory_Indexer));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(820.0), px(580.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let binary_units = AppState::get(cx).config.binary_units;
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = DirectoryIndexerWindow::new(task, binary_units, window, cx);
            // `OnOpened` → `InitializeAsync`: asks for the folder straight away.
            view.browse_folder(window, cx);
            view
        })
    });
    sharex_ui::open_detached(opened, "Directory indexer window", cx);
}

/// `UploadManager.IndexFolder()`: asks for a folder, then indexes and uploads it with the default task settings
/// (`TaskHelpers.ExecuteJob` passes none for this job).
pub fn index_folder_dialog(cx: &mut App) {
    let task = AppState::get(cx).default_task_settings();
    let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder(), cx);
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(folder) = paths.into_iter().next()
        {
            cx.update(|cx| index_folder(folder, task, cx));
        }
    })
    .detach();
}

/// `UploadManager.IndexFolder(folderPath)`: indexes the folder off the UI thread with the task's indexer settings and
/// uploads the output as text, named with the output format's extension. A folder that does not exist is ignored; an
/// indexing error is logged.
pub fn index_folder(folder: PathBuf, task: TaskSettings, cx: &mut App) {
    if !folder.is_dir() {
        return;
    }
    let settings = settings_of(&task.tools(), AppState::get(cx).config.binary_units);
    cx.spawn(async move |cx| {
        let output = settings.output;
        let folder_text = folder.to_string_lossy().into_owned();
        let result = sharex_ui::large_stack::spawn_fallible("directory-index", move || indexer::index(&folder_text, &settings)).await;
        match result {
            Ok(source) if !source.is_empty() => {
                cx.update(|cx| crate::upload_jobs::upload_text_with_extension(source, task, extension(output), cx));
            }
            Ok(_) => {}
            Err(e) => log::warn!("indexing {} failed: {e:#}", folder.display()),
        }
    })
    .detach();
}

/// The file extension of an output format (`IndexerOutput.ToString().ToLowerInvariant()`, which is also each
/// choice's `Extension`).
pub fn extension(output: IndexerOutput) -> &'static str {
    match output {
        IndexerOutput::Txt => "txt",
        IndexerOutput::Html => "html",
        IndexerOutput::Xml => "xml",
        IndexerOutput::Json => "json",
    }
}

/// The name legacy's JSON settings give an output format (`StringEnumConverter`).
fn output_name(output: IndexerOutput) -> &'static str {
    match output {
        IndexerOutput::Txt => "Txt",
        IndexerOutput::Html => "Html",
        IndexerOutput::Xml => "Xml",
        IndexerOutput::Json => "Json",
    }
}

/// Reads an output format as legacy writes it (its name) or as an older file may have it (its number).
fn parse_output(value: &Value) -> Option<IndexerOutput> {
    const ALL: [IndexerOutput; 4] = [IndexerOutput::Txt, IndexerOutput::Html, IndexerOutput::Xml, IndexerOutput::Json];
    match value {
        Value::String(name) => ALL.into_iter().find(|o| output_name(*o).eq_ignore_ascii_case(name.trim())),
        Value::Number(n) => n.as_u64().and_then(|n| ALL.get(n as usize).copied()),
        _ => None,
    }
}

/// `ToolsSettingsReference.IndexerSettings` of a task: the settings saved under `IndexerSettings`, each missing or
/// unreadable property at its `[DefaultValue]`, and `BinaryUnits` from the application settings (legacy sets it
/// before opening the window and never saves it).
pub fn settings_of(tools: &TaskSettingsTools, binary_units: bool) -> IndexerSettings {
    let mut settings = IndexerSettings::default();
    if let Some(Value::Object(o)) = tools.other.get(SETTINGS_KEY) {
        let flag = |key: &str, default: bool| o.get(key).and_then(Value::as_bool).unwrap_or(default);
        // A `null` string is legacy's `?? string.Empty` in the view model.
        let text = |key: &str, default: &str| match o.get(key) {
            Some(Value::String(t)) => t.clone(),
            Some(Value::Null) => String::new(),
            _ => default.to_string(),
        };
        if let Some(output) = o.get("Output").and_then(parse_output) {
            settings.output = output;
        }
        settings.skip_hidden_folders = flag("SkipHiddenFolders", settings.skip_hidden_folders);
        settings.skip_hidden_files = flag("SkipHiddenFiles", settings.skip_hidden_files);
        settings.skip_files = flag("SkipFiles", settings.skip_files);
        if let Some(depth) = o.get("MaxDepthLevel").and_then(Value::as_i64) {
            // `Math.Max(settings.MaxDepthLevel, 0)`.
            settings.max_depth_level = depth.clamp(0, i64::from(i32::MAX)) as i32;
        }
        settings.show_size_info = flag("ShowSizeInfo", settings.show_size_info);
        settings.add_footer = flag("AddFooter", settings.add_footer);
        settings.indentation_text = text("IndentationText", &settings.indentation_text);
        settings.add_empty_line_after_folders = flag("AddEmptyLineAfterFolders", settings.add_empty_line_after_folders);
        settings.use_custom_css_file = flag("UseCustomCSSFile", settings.use_custom_css_file);
        settings.display_path = flag("DisplayPath", settings.display_path);
        settings.display_path_limited = flag("DisplayPathLimited", settings.display_path_limited);
        settings.custom_css_file_path = text("CustomCSSFilePath", &settings.custom_css_file_path);
        settings.use_attribute = flag("UseAttribute", settings.use_attribute);
        settings.create_parseable_json = flag("CreateParseableJson", settings.create_parseable_json);
    }
    settings.binary_units = binary_units;
    settings
}

/// Writes the settings into `tools` under `IndexerSettings`, with legacy's property names, keeping any other
/// properties already there.
pub fn store_settings(tools: &mut TaskSettingsTools, settings: &IndexerSettings) {
    let entry = tools.other.entry(SETTINGS_KEY).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let Value::Object(o) = entry else { return };
    o.insert("Output".into(), output_name(settings.output).into());
    o.insert("SkipHiddenFolders".into(), settings.skip_hidden_folders.into());
    o.insert("SkipHiddenFiles".into(), settings.skip_hidden_files.into());
    o.insert("SkipFiles".into(), settings.skip_files.into());
    o.insert("MaxDepthLevel".into(), settings.max_depth_level.into());
    o.insert("ShowSizeInfo".into(), settings.show_size_info.into());
    o.insert("AddFooter".into(), settings.add_footer.into());
    o.insert("IndentationText".into(), settings.indentation_text.clone().into());
    o.insert("AddEmptyLineAfterFolders".into(), settings.add_empty_line_after_folders.into());
    o.insert("UseCustomCSSFile".into(), settings.use_custom_css_file.into());
    o.insert("DisplayPath".into(), settings.display_path.into());
    o.insert("DisplayPathLimited".into(), settings.display_path_limited.into());
    o.insert("CustomCSSFilePath".into(), settings.custom_css_file_path.clone().into());
    o.insert("UseAttribute".into(), settings.use_attribute.into());
    o.insert("CreateParseableJson".into(), settings.create_parseable_json.into());
}

/// A number typed in the Maximum depth box: whole levels from 0 to [`MAX_DEPTH`] (`FormatString="0"`); text that is
/// not a number keeps the last value.
pub fn parse_depth(text: &str) -> Option<i32> {
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(value.round().clamp(0.0, f64::from(MAX_DEPTH)) as i32)
}

/// `CanIndex`: not busy, and the folder exists.
pub fn can_index(busy: bool, folder: &str) -> bool {
    !busy && !folder.is_empty() && Path::new(folder).is_dir()
}

/// `HasSource`: output that is not only whitespace.
pub fn has_source(source: &str) -> bool {
    !source.trim().is_empty()
}

/// The name the Save dialog suggests: "Index for {folder}" with the extension of the format (legacy passes the
/// extension as the dialog's `DefaultExtension`).
pub fn save_file_name(folder: &str, output: IndexerOutput) -> String {
    let name = tr(s::DirectoryIndexerViewModel_Index_for).replace("{0}", &folder_name(folder));
    format!("{name}.{}", extension(output))
}

/// `Path.GetFileName(FolderPath.TrimEnd(separators))`.
fn folder_name(folder: &str) -> String {
    let trimmed = folder.trim_end_matches(['/', std::path::MAIN_SEPARATOR]);
    file_name(trimmed)
}

/// Writes the index where the save dialog pointed. A name typed without an extension gets the format's (legacy's
/// `DefaultExtension`) where the dialog did not add it (a portal on Linux). The dialog only asked about overwriting the typed name, so that file
/// is created only if it does not exist yet; otherwise the error names it and nothing is written.
pub fn save_index(path: &Path, extension: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if path.extension().is_some() {
        return std::fs::write(path, bytes);
    }
    let with = path.with_extension(extension);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&with)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", with.display())))
}

/// What Save as writes: the output as UTF-8 with a byte order mark (`new UTF8Encoding(true)`).
pub fn saved_bytes(source: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(source.len() + 3);
    bytes.extend_from_slice(b"\xEF\xBB\xBF");
    bytes.extend_from_slice(source.as_bytes());
    bytes
}

/// The first dropped folder (`OnDrop` takes the first `IStorageFolder`; files are ignored).
pub fn dropped_folder(paths: &[PathBuf]) -> Option<&Path> {
    paths.iter().map(PathBuf::as_path).find(|p| p.is_dir())
}

/// The toggles, each bound to one setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    SkipHiddenFolders,
    SkipHiddenFiles,
    FoldersOnly,
    ShowSizes,
    AddFooter,
    EmptyLineAfterFolders,
    DisplayPath,
    DisplayPathLimited,
    UseCustomCss,
    UseAttribute,
    CreateParseableJson,
}

impl Toggle {
    fn id(self) -> &'static str {
        match self {
            Toggle::SkipHiddenFolders => "indexer-skip-hidden-folders",
            Toggle::SkipHiddenFiles => "indexer-skip-hidden-files",
            Toggle::FoldersOnly => "indexer-folders-only",
            Toggle::ShowSizes => "indexer-show-sizes",
            Toggle::AddFooter => "indexer-add-footer",
            Toggle::EmptyLineAfterFolders => "indexer-empty-line",
            Toggle::DisplayPath => "indexer-display-path",
            Toggle::DisplayPathLimited => "indexer-display-path-limited",
            Toggle::UseCustomCss => "indexer-use-custom-css",
            Toggle::UseAttribute => "indexer-use-attribute",
            Toggle::CreateParseableJson => "indexer-parseable-json",
        }
    }

    fn label(self) -> &'static str {
        tr(match self {
            Toggle::SkipHiddenFolders => s::DirectoryIndexerWindow_Skip_hidden_folders,
            Toggle::SkipHiddenFiles => s::DirectoryIndexerWindow_Skip_hidden_files,
            Toggle::FoldersOnly => s::DirectoryIndexerWindow_Folders_only,
            Toggle::ShowSizes => s::DirectoryIndexerWindow_Show_sizes,
            Toggle::AddFooter => s::DirectoryIndexerWindow_Add_generated_by_footer,
            Toggle::EmptyLineAfterFolders => s::DirectoryIndexerWindow_Empty_line_after_folders,
            Toggle::DisplayPath => s::DirectoryIndexerWindow_Display_folder_paths,
            Toggle::DisplayPathLimited => s::DirectoryIndexerWindow_Limit_paths_to_root_folder,
            Toggle::UseCustomCss => s::DirectoryIndexerWindow_Use_custom_CSS_file,
            Toggle::UseAttribute => s::DirectoryIndexerWindow_Write_information_as_attributes,
            Toggle::CreateParseableJson => s::DirectoryIndexerWindow_Create_parseable_structured_JSON,
        })
    }

    /// The setting the toggle shows and changes.
    pub fn value(self, settings: &mut IndexerSettings) -> &mut bool {
        match self {
            Toggle::SkipHiddenFolders => &mut settings.skip_hidden_folders,
            Toggle::SkipHiddenFiles => &mut settings.skip_hidden_files,
            Toggle::FoldersOnly => &mut settings.skip_files,
            Toggle::ShowSizes => &mut settings.show_size_info,
            Toggle::AddFooter => &mut settings.add_footer,
            Toggle::EmptyLineAfterFolders => &mut settings.add_empty_line_after_folders,
            Toggle::DisplayPath => &mut settings.display_path,
            Toggle::DisplayPathLimited => &mut settings.display_path_limited,
            Toggle::UseCustomCss => &mut settings.use_custom_css_file,
            Toggle::UseAttribute => &mut settings.use_attribute,
            Toggle::CreateParseableJson => &mut settings.create_parseable_json,
        }
    }
}

/// `CanLimitDisplayPath`: the Limit paths row is enabled for HTML output with Display folder paths on.
pub fn can_limit_display_path(settings: &IndexerSettings) -> bool {
    settings.output == IndexerOutput::Html && settings.display_path
}

pub struct DirectoryIndexerWindow {
    task: TaskSettings,
    settings: IndexerSettings,
    /// `FolderPath`.
    folder: String,
    /// Whether `folder` existed when it was set.
    folder_exists: bool,
    depth_input: Entity<InputState>,
    indentation_input: Entity<InputState>,
    css_input: Entity<InputState>,
    /// `Source`, shown in the read-only text box.
    source: String,
    /// The format `source` was generated in.
    source_output: IndexerOutput,
    output_view: Entity<TextareaState>,
    busy: bool,
    /// The format changed while indexing: index again when it finishes.
    reindex: bool,
    /// A Save as is waiting for its dialog or its write.
    saving: bool,
    /// `ErrorMessage`.
    error: String,
    output_open: bool,
    index_task: Option<Task<()>>,
    options_scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DirectoryIndexerWindow {
    fn new(task: TaskSettings, binary_units: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = settings_of(&task.tools(), binary_units);
        let depth_input = cx.new(|cx| InputState::new(window, cx).default_value(settings.max_depth_level.to_string()));
        sharex_ui::text_undo::number_box(&depth_input, cx);
        let indentation_input = cx.new(|cx| InputState::new(window, cx).default_value(settings.indentation_text.clone()));
        let css_input = cx.new(|cx| InputState::new(window, cx).default_value(settings.custom_css_file_path.clone()));
        let output_view = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false)));
        let subscriptions = vec![
            cx.subscribe_in(&depth_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.depth_event(state, e, window, cx)),
            // `OnIndentationTextChanged`.
            cx.subscribe(&indentation_input, |this: &mut Self, state, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.settings.indentation_text = state.read(cx).value().to_string();
                    this.persist(cx);
                }
            }),
            // `OnCustomCSSFilePathChanged`.
            cx.subscribe(&css_input, |this: &mut Self, state, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.settings.custom_css_file_path = state.read(cx).value().to_string();
                    this.persist(cx);
                }
            }),
        ];
        Self {
            task,
            source_output: settings.output,
            settings,
            folder: String::new(),
            folder_exists: false,
            depth_input,
            indentation_input,
            css_input,
            source: String::new(),
            output_view,
            busy: false,
            reindex: false,
            saving: false,
            error: String::new(),
            output_open: false,
            index_task: None,
            options_scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// Keeps the settings in the default task settings, as legacy's view model writes every change straight into the
    /// shared `IndexerSettings` (`PersistSettings` and the `On…Changed` handlers). They are saved with the
    /// application settings.
    fn persist(&self, cx: &mut App) {
        let state = AppState::get_mut(cx);
        store_settings(state.config.default_task_settings.tools_settings.get_or_insert_with(TaskSettingsTools::default), &self.settings);
    }

    /// The Maximum depth box: a valid number takes effect as it is typed; on Enter or leaving the box the text shows
    /// the value in use again, as `NumericUpDown` does when it commits.
    fn depth_event(&mut self, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_depth(&state.read(cx).value())
                    && v != self.settings.max_depth_level
                {
                    self.settings.max_depth_level = v;
                    self.persist(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = self.settings.max_depth_level.to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// A spinner click. `set_value` sends no change event, so the setting is updated here.
    fn step_depth(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.settings.max_depth_level.saturating_add(delta).clamp(0, MAX_DEPTH);
        self.settings.max_depth_level = v;
        self.persist(cx);
        self.depth_input.set_text(v.to_string(), window, cx);
        cx.notify();
    }

    fn set_folder(&mut self, folder: &Path) {
        self.folder = folder.to_string_lossy().into_owned();
        self.folder_exists = folder.is_dir();
    }

    fn can_index(&self) -> bool {
        can_index(self.busy, &self.folder)
    }

    fn set_source(&mut self, source: String, window: &mut Window, cx: &mut Context<Self>) {
        let shown = if self.preview_shows(&source) { source.clone() } else { String::new() };
        self.output_view.set_text(shown, window, cx);
        self.source = source;
    }

    /// Only text, XML and JSON output is shown; HTML gets a notice instead (`CanPreview`).
    fn preview_shows(&self, source: &str) -> bool {
        has_source(source) && self.source_output != IndexerOutput::Html
    }

    /// `BrowseFolderAsync`: picks a folder, then indexes it.
    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(tr(s::DirectoryIndexerWindow_Select_folder_to_index_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.busy {
                        return;
                    }
                    this.set_folder(&folder);
                    this.index(window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `BrowseCSSAsync`.
    fn browse_css(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::css_types()).title(tr(s::DirectoryIndexerWindow_Select_CSS_file_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    let path = file.to_string_lossy().into_owned();
                    // `set_value` sends no change event, so the setting is stored here.
                    this.settings.custom_css_file_path = path.clone();
                    this.persist(cx);
                    this.css_input.set_text(path, window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `IndexAsync`: indexes the folder off the UI thread; an error shows its message under the output.
    fn index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_index() {
            return;
        }
        self.persist(cx);
        self.busy = true;
        self.reindex = false;
        self.error.clear();
        self.set_source(String::new(), window, cx);
        let folder = self.folder.clone();
        let settings = self.settings.clone();
        cx.notify();
        self.index_task = Some(cx.spawn_in(window, async move |this, cx| {
            let output = settings.output;
            let result = sharex_ui::large_stack::spawn_fallible("directory-index", move || indexer::index(&folder, &settings)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(source) => {
                        this.source_output = output;
                        this.set_source(source, window, cx);
                    }
                    Err(e) => {
                        log::warn!("directory indexing failed: {e:#}");
                        this.error = format!("{e:#}");
                    }
                }
                if this.reindex {
                    this.index(window, cx);
                }
                cx.notify();
            });
        }));
    }

    /// `OnSelectedOutputChanged`: indexes again in the new format.
    fn select_output(&mut self, output: IndexerOutput, window: &mut Window, cx: &mut Context<Self>) {
        self.output_open = false;
        if output != self.settings.output {
            self.settings.output = output;
            self.persist(cx);
            if self.busy {
                self.reindex = true;
            } else {
                self.index(window, cx);
            }
        }
        cx.notify();
    }

    fn toggle(&mut self, toggle: Toggle, cx: &mut Context<Self>) {
        let value = toggle.value(&mut self.settings);
        *value = !*value;
        self.persist(cx);
        cx.notify();
    }

    /// `SaveAsAsync`: saves the output where the user picks, then closes the window.
    fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !has_source(&self.source) || self.saving {
            return;
        }
        // Until the dialog is closed or the file written: no second save meanwhile.
        self.saving = true;
        cx.notify();
        let name = save_file_name(&self.folder, self.source_output);
        let dir = PathBuf::from(&self.folder);
        let ext = extension(self.source_output);
        // `FileTypeChoices`: "<EXT> file", then All.
        let types = [sharex_ui::save_dialog::FileType::new(tr(s::DirectoryIndexerWindow_File_type).replace("{0}", &ext.to_uppercase()), &[ext]), sharex_ui::open_dialog::all_files()];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &types, cx);
        let bytes = saved_bytes(&self.source);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    cx.notify();
                });
                return;
            };
            let result = sharex_ui::large_stack::spawn_fallible("directory-index-save", move || save_index(&path, ext, &bytes)).await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => window.remove_window(),
                Err(e) => {
                    log::warn!("saving the directory index failed: {e}");
                    this.saving = false;
                    this.error = e.to_string();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `UploadAsync`: uploads the output as a text task named with the format's extension, then closes the window.
    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !has_source(&self.source) {
            return;
        }
        crate::upload_jobs::upload_text_with_extension(self.source.clone(), self.task.clone(), extension(self.source_output), cx);
        window.remove_window();
    }

    /// `OnDrop`: a dropped folder becomes the folder to index (Generate output indexes it).
    fn drop_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(folder) = dropped_folder(paths.paths()) {
            self.set_folder(&folder);
            cx.notify();
        }
    }

    /// A `115,*` row: the `row-label` and its control, 10 apart.
    fn row(label: &'static str, control: impl IntoElement, p: &Palette) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(115.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(label))
            .child(div().flex_1().min_w_0().flex().child(control))
    }

    /// A `*,Auto` row (MinHeight 30) of normal text and a `ToggleSwitch` without its On and Off text; only the switch
    /// takes a click.
    fn switch_row(&self, toggle: Toggle, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let mut settings = self.settings.clone();
        let on = *toggle.value(&mut settings);
        form::switch_row(toggle.id(), toggle.label(), on, enabled, p, cx.listener(move |this, _, _, cx| this.toggle(toggle, cx)))
    }

    /// A `NumericUpDown` (height 40) with its placeholder: the number box, with the two spinner buttons side by side.
    fn depth_box(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = self.settings.max_depth_level;
        let spin = |suffix: &'static str, up: bool, delta: i32| {
            let on = if up { value < MAX_DEPTH } else { value > 0 };
            sharex_ui::form::spin_button(SharedString::from(format!("indexer-depth-{suffix}")), up, on, p, cx.listener(move |this, _, window, cx| this.step_depth(delta, window, cx)))
        };
        // `TextAlignment="Center"`: the input is as wide as its text (and the caret), centred in the box.
        let text = SharedString::from(self.depth_input.read(cx).value().to_string());
        let run = gpui::TextRun { len: text.len(), font: sharex_ui::fonts::font(sharex_ui::fonts::INTER), color: hsla(p.text), background_color: None, underline: None, strikethrough: None };
        let text_width = f32::from(window.text_system().shape_line(text, px(13.0), &[run], None).width).ceil() + 2.0;
        fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .pr(px(0.0))
            .relative()
            .child(
                sharex_ui::text_menu::beside_text(div().flex_1().h_full().min_w_0().mr(px(6.0)).flex().items_center().justify_center())
                    .child(div().w(px(text_width)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.depth_input).appearance(false).px_0(), tr(s::DirectoryIndexerWindow_Maximum_depth)), &self.depth_input))),
            )
            .children(fields::watermark(&self.depth_input, tr(s::DirectoryIndexerWindow_0_is_unlimited), 8.0, cx))
            .child(sharex_ui::text_menu::keeps_press(div().h_full().flex()).child(spin("up", true, 1)).child(spin("down", false, -1)))
    }

    fn output_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = indexer::output_choices();
        let names: Vec<SharedString> = choices
            .iter()
            .map(|c| SharedString::from(if c.value == IndexerOutput::Txt { tr(s::DirectoryIndexerViewModel_Text) } else { c.name }))
            .collect();
        let selected = choices.iter().position(|c| c.value == self.settings.output).unwrap_or(0);
        let trigger = sharex_ui::a11y::name(fields::combo("indexer-output", names.get(selected).cloned(), "", true, p).font_weight(gpui::FontWeight::NORMAL), tr(s::DirectoryIndexerWindow_Output_format)).on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
            if sharex_ui::dismiss::just_closed("indexer-output", e) {
                return;
            }
            this.output_open = !this.output_open;
            cx.notify();
        }));
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            if let Some(choice) = indexer::output_choices().get(index) {
                this.select_output(choice.value, window, cx);
            }
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.output_open = open;
            cx.notify();
        });
        let keys = ComboKeys::new(self.output_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (trigger, list_keys) = combo::attach("indexer-output", trigger, keys, p, window, cx);
        let mut el = div().relative().child(trigger);
        if self.output_open {
            // The popup is as wide as the box (82px on the reference). The reference's `ItemTemplate` sets
            // `FontWeight="Normal"`.
            let list =form::combo_list_weighted("indexer-output-list", names, selected, 80.0, list_keys, gpui::FontWeight::NORMAL, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    fn options(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let output = self.settings.output;
        let index_options = tool_panel(p)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_heading(tr(s::DirectoryIndexerWindow_Index_options), p))
            .child(Self::row(tr(s::DirectoryIndexerWindow_Output_format), self.output_combo(p, window, cx), p))
            .child(Self::row(tr(s::DirectoryIndexerWindow_Maximum_depth), self.depth_box(p, window, cx), p))
            .child(self.switch_row(Toggle::SkipHiddenFolders, true, p, cx))
            .child(self.switch_row(Toggle::SkipHiddenFiles, true, p, cx))
            .child(self.switch_row(Toggle::FoldersOnly, true, p, cx))
            .child(self.switch_row(Toggle::ShowSizes, true, p, cx))
            .child(self.switch_row(Toggle::AddFooter, true, p, cx));

        let format_options = match output {
            IndexerOutput::Txt => tool_panel(p)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_heading(tr(s::DirectoryIndexerWindow_Text_output), p))
                .child(Self::row(
                    tr(s::DirectoryIndexerWindow_Indentation),
                    fields::text_box_for(&gpui::Focusable::focus_handle(&self.indentation_input, cx), true, p).flex_1().min_w_0().child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.indentation_input), tr(s::DirectoryIndexerWindow_Indentation)), &self.indentation_input))),
                    p,
                ))
                .child(self.switch_row(Toggle::EmptyLineAfterFolders, true, p, cx)),
            IndexerOutput::Html => {
                let css = self.settings.use_custom_css_file;
                tool_panel(p)
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(section_heading(tr(s::DirectoryIndexerWindow_HTML_output), p))
                    .child(self.switch_row(Toggle::DisplayPath, true, p, cx))
                    .child(self.switch_row(Toggle::DisplayPathLimited, can_limit_display_path(&self.settings), p, cx))
                    .child(self.switch_row(Toggle::UseCustomCss, true, p, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(text_input(&self.css_input, tr(s::DirectoryIndexerWindow_Select_a_CSS_file), css, p, cx))
                            .child(
                                plain_button("indexer-css-browse", tr(s::DirectoryIndexerWindow_Browse), css, p)
                                    .when(css, |d| d.on_click(cx.listener(|this, _, window, cx| this.browse_css(window, cx)))),
                            ),
                    )
            }
            IndexerOutput::Xml => tool_panel(p)
                .flex()
                .flex_col()
                .gap(px(9.0))
                .child(section_heading(tr(s::DirectoryIndexerWindow_XML_output), p))
                .child(self.switch_row(Toggle::UseAttribute, true, p, cx)),
            IndexerOutput::Json => tool_panel(p)
                .flex()
                .flex_col()
                .gap(px(9.0))
                .child(section_heading(tr(s::DirectoryIndexerWindow_JSON_output), p))
                .child(self.switch_row(Toggle::CreateParseableJson, true, p, cx)),
        };

        // `ScrollViewer` (vertical only) around a `StackPanel Spacing="12" Margin="0,0,10,0"`.
        div()
            .w(px(360.0))
            .flex_none()
            .min_h_0()
            .relative()
            .child(
                sharex_ui::focus::scroll_viewer(div(), &self.options_scroll)
                    .id("indexer-options")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.options_scroll)
                    .child(div().mr(px(10.0)).flex().flex_col().gap(px(12.0)).child(index_options).child(format_options))
                    .vertical_scroll_bar(&self.options_scroll, cx),
            )
    }

    fn output_panel(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let has_source = has_source(&self.source);
        let mut body = div().flex_1().min_h_0().relative().mx(px(12.0)).mb(px(12.0));
        if self.preview_shows(&self.source) {
            // `TextBox` read-only, no wrapping, Consolas, both scroll bars on demand.
            body = body.child(
                div()
                    .size_full()
                    .px(px(5.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .text_font(crate::main_window::monospace_font())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text))
                    .child(sharex_ui::text_menu::frame(true))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(&self.output_view, cx), true, p))
                    .child(
                        sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&self.output_view)
                            .appearance(false)
                            // Named after the panel's heading (D034).
                            .aria_label(tr(s::DirectoryIndexerWindow_Generated_output))
                            .readonly(true)
                            .with_size(gpui::component::Size::XSmall)
                            .text_size(px(13.0))
                            // Consolas 13 lines are 16.33 apart in the reference's TextBox (10 lines measured).
                            .line_height(px(16.33))
                            .h_full(), &self.output_view)),
                    ),
            );
        } else if has_source {
            body = body.child(notice(i::FILE_CODE, tr(s::DirectoryIndexerWindow_The_HTML_index_was_generated_successfully_HTML_preview_is_unavailable_but_the_output_is_ready_to_save_or_upload), p));
        } else {
            body = body.child(notice(i::FOLDER_TREE, tr(s::DirectoryIndexerWindow_Choose_a_folder_and_generate_output_Nothing_is_saved_until_you_use_Save_as_or_Upload), p));
        }
        div().flex_1().min_w_0().min_h_0().child(
            tool_panel(p)
                .p_0()
                .size_full()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .m(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(section_heading(tr(s::DirectoryIndexerWindow_Generated_output), p).flex_1())
                        .when(has_source, |d| {
                            d.child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.accent_text)).child(tr(s::DirectoryIndexerWindow_Ready_to_save_or_upload)))
                        }),
                )
                .child(
                    // `ProgressBar Height="4" IsIndeterminate="True"`, kept in the layout only while busy.
                    div().when(self.busy, |d| {
                        d.h(px(4.0)).relative().overflow_hidden().child(
                            div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
                                "indexer-busy",
                                Animation::new(Duration::from_millis(1500)).repeat(),
                                |d, t| d.left(relative(-0.4 + 1.4 * t)),
                            ),
                        )
                    }),
                )
                .child(body),
        )
    }
}

/// A `TextBox` with its placeholder, disabled when `enabled` is false ([`fields::text_box_with`]). It is named after the
/// placeholder (D034).
fn text_input(state: &Entity<InputState>, placeholder: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Div {
    let frame = fields::text_box_for(&gpui::Focusable::focus_handle(state, cx), enabled, p).flex_1().min_w_0().relative();
    sharex_ui::focus::skip_input(state, !enabled, cx);
    frame
        .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), placeholder).readonly(!enabled), state)))
        .children(fields::watermark(state, placeholder, 8.0, cx))
        .when(!enabled, |d| d.child(fields::disabled_input_cover()))
}

/// A `Button` with text content (Inter), drawn disabled when `enabled` is false.
fn plain_button(id: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, sharex_ui::controls::ButtonContent::Text, enabled, p), label).child(label)
}

/// A `Button` holding an icon and a `TextBlock` in a `StackPanel Spacing="8"`, drawn disabled when `enabled` is false.
fn icon_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    sharex_ui::content_text(sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, !enabled), label))
        .min_h(px(40.0))
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest))
        .child(fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(icon_key, size, false, enabled, p), fields::button_text_block(label, cx)))
}

/// The empty and HTML states of the output: a 44px icon above wrapped, centred text, at most 390 wide.
fn notice(icon_key: &'static str, text: &'static str, p: &Palette) -> gpui::Div {
    div().absolute().inset_0().flex().items_center().justify_center().child(
        div()
            .max_w(px(390.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(icon(icon_key, 44.0, p.text_secondary))
            .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).text_center().child(sharex_ui::line_text::wrapping(text))),
    )
}

impl Render for DirectoryIndexerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_index = !self.busy && self.folder_exists;
        let has_source = has_source(&self.source);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let folder_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(section_heading(tr(s::DirectoryIndexerWindow_Folder), &p))
            .child(path_text(self.folder.clone(), &p).flex_1())
            .child(
                plain_button("indexer-browse", tr(s::DirectoryIndexerWindow_Browse), !self.busy, &p)
                    .when(!self.busy, |d| d.on_click(cx.listener(|this, _, window, cx| this.browse_folder(window, cx)))),
            )
            .child(
                icon_button("indexer-generate", i::FOLDER_SEARCH, tr(s::DirectoryIndexerWindow_Generate_output), can_index, &p, cx)
                    .when(can_index, |d| d.on_click(cx.listener(|this, _, window, cx| this.index(window, cx)))),
            );
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div().flex_1().min_w_0().when(!self.error.trim().is_empty(), |d| {
                    d.font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(self.error.clone()))
                }),
            )
            .child(
                icon_button("indexer-save", i::SAVE, tr(s::DirectoryIndexerWindow_Save_as), has_source && !self.saving, &p, cx)
                    .when(has_source && !self.saving, |d| d.on_click(cx.listener(|this, _, window, cx| this.save_as(window, cx)))),
            )
            .child(
                icon_button("indexer-upload", i::UPLOAD, tr(s::DirectoryIndexerWindow_Upload), has_source, &p, cx)
                    .when(has_source, |d| d.on_click(cx.listener(|this, _, window, cx| this.upload(window, cx)))),
            );
        div()
            .id("directory-indexer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(folder_panel)
            .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(self.options(&p, window, cx)).child(self.output_panel(&p, cx)))
            .child(actions)
            .when(self.output_open, |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        sharex_ui::dismiss::closed_by_press("indexer-output", w.mouse_position());
                        v.output_open = false;
                        cx.notify();
                    });
                }))
            })
            // `DragDrop.AllowDrop`: a dropped folder is the one to index.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.drop_paths(paths, cx)))
    }
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    #[test]
    fn missing_settings_are_legacy_defaults_with_the_app_units() {
        let tools = TaskSettingsTools::default();
        let settings = settings_of(&tools, true);
        assert_eq!(settings, IndexerSettings { binary_units: true, ..IndexerSettings::default() });
        assert_eq!(settings.output, IndexerOutput::Html);
        assert_eq!(settings.indentation_text, "|___");
    }

    #[test]
    fn settings_round_trip_with_legacy_names() {
        let mut tools = TaskSettingsTools::default();
        tools.other.insert(SETTINGS_KEY.into(), serde_json::json!({ "Unknown": 7 }));
        let settings = IndexerSettings {
            output: IndexerOutput::Json,
            skip_hidden_folders: false,
            skip_hidden_files: false,
            skip_files: true,
            max_depth_level: 3,
            show_size_info: false,
            add_footer: false,
            indentation_text: "--".into(),
            add_empty_line_after_folders: true,
            use_custom_css_file: true,
            display_path: true,
            display_path_limited: true,
            custom_css_file_path: "/x/a.css".into(),
            use_attribute: false,
            create_parseable_json: false,
            binary_units: true,
        };
        store_settings(&mut tools, &settings);
        let stored = &tools.other[SETTINGS_KEY];
        assert_eq!(stored["Output"], "Json");
        assert_eq!(stored["SkipFiles"], true);
        assert_eq!(stored["MaxDepthLevel"], 3);
        assert_eq!(stored["UseCustomCSSFile"], true);
        assert_eq!(stored["CustomCSSFilePath"], "/x/a.css");
        // Other properties stay, and BinaryUnits is never saved (`[JsonIgnore]`).
        assert_eq!(stored["Unknown"], 7);
        assert!(stored.get("BinaryUnits").is_none());
        assert_eq!(settings_of(&tools, true), settings);
        assert_eq!(settings_of(&tools, false), IndexerSettings { binary_units: false, ..settings });
    }

    #[test]
    fn legacy_values_are_read_leniently() {
        let mut tools = TaskSettingsTools::default();
        tools.other.insert(
            SETTINGS_KEY.into(),
            serde_json::json!({ "Output": 0, "MaxDepthLevel": -4, "IndentationText": null, "ShowSizeInfo": "yes" }),
        );
        let settings = settings_of(&tools, false);
        assert_eq!(settings.output, IndexerOutput::Txt);
        assert_eq!(settings.max_depth_level, 0);
        assert_eq!(settings.indentation_text, "");
        // A value of the wrong type keeps the default.
        assert!(settings.show_size_info);
        for (value, output) in [("txt", IndexerOutput::Txt), ("HTML", IndexerOutput::Html), ("Xml", IndexerOutput::Xml), ("json", IndexerOutput::Json)] {
            assert_eq!(parse_output(&Value::from(value)), Some(output));
        }
        assert_eq!(parse_output(&Value::from("Csv")), None);
        assert_eq!(parse_output(&Value::from(9)), None);
        // Something other than an object under the key is replaced when saving.
        tools.other.insert(SETTINGS_KEY.into(), Value::from(1));
        store_settings(&mut tools, &IndexerSettings::default());
        assert_eq!(tools.other[SETTINGS_KEY]["Output"], "Html");
    }

    #[test]
    fn depth_is_whole_levels_in_range() {
        assert_eq!(parse_depth(" 5 "), Some(5));
        assert_eq!(parse_depth("-3"), Some(0));
        assert_eq!(parse_depth("5000"), Some(MAX_DEPTH));
        assert_eq!(parse_depth("2.6"), Some(3));
        assert_eq!(parse_depth(""), None);
        assert_eq!(parse_depth("deep"), None);
    }

    #[test]
    fn indexing_needs_an_existing_folder_and_no_running_index() {
        let dir = temp_dir("can-index");
        let folder = dir.to_string_lossy().into_owned();
        assert!(can_index(false, &folder));
        assert!(!can_index(true, &folder));
        assert!(!can_index(false, ""));
        assert!(!can_index(false, &dir.join("missing").to_string_lossy()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn output_needs_more_than_whitespace() {
        assert!(!has_source(""));
        assert!(!has_source(" \n\t"));
        assert!(has_source("root\n"));
    }

    #[test]
    fn save_name_has_the_folder_and_the_format_extension() {
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(save_file_name(&format!("{sep}tmp{sep}photos{sep}"), IndexerOutput::Html), "Index for photos.html");
        assert_eq!(save_file_name(&format!("{sep}tmp{sep}photos"), IndexerOutput::Txt), "Index for photos.txt");
        assert_eq!(save_file_name("/tmp/photos", IndexerOutput::Json), "Index for photos.json");
        assert_eq!(extension(IndexerOutput::Xml), "xml");
        // Every choice's extension is the one used for saving and uploading.
        for choice in indexer::output_choices() {
            assert_eq!(extension(choice.value), choice.extension);
        }
    }

    #[test]
    fn a_saved_name_without_an_extension_gets_the_format_one() {
        let dir = temp_dir("extension");
        save_index(&dir.join("report"), "html", b"new").unwrap();
        assert_eq!(std::fs::read(dir.join("report.html")).unwrap(), b"new");
        assert!(!dir.join("report").exists());
        // A name the dialog confirmed is overwritten.
        save_index(&dir.join("report.html"), "html", b"again").unwrap();
        assert_eq!(std::fs::read(dir.join("report.html")).unwrap(), b"again");
        // A file the dialog never asked about is not: the save fails and names it.
        let e = save_index(&dir.join("report"), "html", b"lost").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(e.to_string().contains("report.html"));
        assert_eq!(std::fs::read(dir.join("report.html")).unwrap(), b"again");
        assert!(!dir.join("report").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_files_start_with_a_byte_order_mark() {
        assert_eq!(saved_bytes("a"), b"\xEF\xBB\xBFa");
        assert_eq!(saved_bytes(""), b"\xEF\xBB\xBF");
    }

    #[test]
    fn only_folders_are_taken_from_a_drop() {
        let dir = temp_dir("drop");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(dropped_folder(&[file.clone(), sub.clone()]), Some(sub.as_path()));
        assert_eq!(dropped_folder(&[file]), None);
        assert_eq!(dropped_folder(&[]), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn toggles_change_their_own_setting() {
        let all = [
            Toggle::SkipHiddenFolders,
            Toggle::SkipHiddenFiles,
            Toggle::FoldersOnly,
            Toggle::ShowSizes,
            Toggle::AddFooter,
            Toggle::EmptyLineAfterFolders,
            Toggle::DisplayPath,
            Toggle::DisplayPathLimited,
            Toggle::UseCustomCss,
            Toggle::UseAttribute,
            Toggle::CreateParseableJson,
        ];
        for toggle in all {
            let mut settings = IndexerSettings::default();
            let before = settings.clone();
            let v = toggle.value(&mut settings);
            *v = !*v;
            assert_ne!(settings, before, "{toggle:?}");
            // Exactly one setting changed.
            let mut back = settings.clone();
            let v = toggle.value(&mut back);
            *v = !*v;
            assert_eq!(back, before, "{toggle:?}");
        }
        // Each toggle has its own field.
        let mut settings = IndexerSettings::default();
        let fields: std::collections::HashSet<*const bool> = all.iter().map(|t| t.value(&mut settings) as *const bool).collect();
        assert_eq!(fields.len(), all.len());
        assert_eq!(Toggle::FoldersOnly.label(), "Folders only");
    }

    #[test]
    fn limit_paths_needs_html_and_display_paths() {
        let mut settings = IndexerSettings::default();
        assert!(!can_limit_display_path(&settings));
        settings.display_path = true;
        assert!(can_limit_display_path(&settings));
        settings.output = IndexerOutput::Txt;
        assert!(!can_limit_display_path(&settings));
    }
}
