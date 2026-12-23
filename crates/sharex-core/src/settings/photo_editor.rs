//! `EditorSettings`: the Photo editor's preferences, shortcuts and workspace layout, kept in the tools settings
//! (`ToolsSettings.PhotoEditorOptions`) as the other tools' options are. The JSON has the C# property names
//! (System.Text.Json's defaults with enums as strings), so the `PhotoEditor.json` the C# app writes reads the same.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A `null` reads as the default (`RecentFiles ??= []` and the other `??=` of `Normalize`).
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A list of strings: `null` reads as empty, and a `null` entry is left out (C# keeps it, and every use of these
/// lists skips it).
fn strings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<Option<String>>>::deserialize(d)?.unwrap_or_default().into_iter().flatten().collect())
}

/// `Shortcuts`: a `null` gesture means no shortcut, as an empty one does (`GetGesture`'s `IsNullOrWhiteSpace`).
fn shortcuts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    Ok(Option::<BTreeMap<String, Option<String>>>::deserialize(d)?.unwrap_or_default().into_iter().map(|(k, v)| (k, v.unwrap_or_default())).collect())
}

/// `Panels ??= []` and `Panels.RemoveAll(p => p == null)`.
fn panel_groups<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<PanelGroupLayout>, D::Error> {
    Ok(Option::<Vec<Option<PanelGroupLayout>>>::deserialize(d)?.unwrap_or_default().into_iter().flatten().collect())
}

/// `ToolbarGroupLayout`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ToolbarGroupLayout {
    #[serde(deserialize_with = "strings")]
    pub tools: Vec<String>,
}

/// `PanelGroupLayout`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PanelGroupLayout {
    #[serde(deserialize_with = "strings")]
    pub panels: Vec<String>,
    pub selected: Option<String>,
    pub collapsed: bool,
    pub height: f64,
}

impl Default for PanelGroupLayout {
    fn default() -> Self {
        Self { panels: Vec::new(), selected: None, collapsed: false, height: 1.0 }
    }
}

/// `System.Drawing.Point` as System.Text.Json writes it (`IsEmpty` is read-only, so it's ignored when read, and it is
/// written from the values, as C# computes it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DrawingPoint {
    #[serde(skip_deserializing)]
    pub is_empty: bool,
    pub x: i32,
    pub y: i32,
}

impl DrawingPoint {
    pub fn new(x: i32, y: i32) -> Self {
        Self { is_empty: x == 0 && y == 0, x, y }
    }

    pub fn empty(&self) -> bool {
        self.x == 0 && self.y == 0
    }
}

/// `System.Drawing.Size` as System.Text.Json writes it (`IsEmpty` written from the values).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DrawingSize {
    #[serde(skip_deserializing)]
    pub is_empty: bool,
    pub width: i32,
    pub height: i32,
}

impl DrawingSize {
    pub fn new(width: i32, height: i32) -> Self {
        Self { is_empty: width == 0 && height == 0, width, height }
    }

    pub fn empty(&self) -> bool {
        self.width == 0 && self.height == 0
    }
}

impl Serialize for DrawingPoint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Point", 3)?;
        st.serialize_field("IsEmpty", &self.empty())?;
        st.serialize_field("X", &self.x)?;
        st.serialize_field("Y", &self.y)?;
        st.end()
    }
}

impl Serialize for DrawingSize {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Size", 3)?;
        st.serialize_field("IsEmpty", &self.empty())?;
        st.serialize_field("Width", &self.width)?;
        st.serialize_field("Height", &self.height)?;
        st.end()
    }
}

/// `ShareX.HelpersLib.WindowState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WindowState {
    #[serde(deserialize_with = "nullable")]
    pub location: DrawingPoint,
    #[serde(deserialize_with = "nullable")]
    pub size: DrawingSize,
    pub is_maximized: bool,
}

/// `ResampleMethod`, under the names the settings store. Read as `JsonStringEnumConverter` reads it: the name in any
/// case, or the number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Resample {
    NearestNeighbor,
    Bilinear,
    #[default]
    Bicubic,
    BicubicSmoother,
    BicubicSharper,
    Lanczos,
}

impl Resample {
    pub const ALL: [Resample; 6] = [Resample::NearestNeighbor, Resample::Bilinear, Resample::Bicubic, Resample::BicubicSmoother, Resample::BicubicSharper, Resample::Lanczos];
    const NAMES: [&'static str; 6] = ["NearestNeighbor", "Bilinear", "Bicubic", "BicubicSmoother", "BicubicSharper", "Lanczos"];
}

impl<'de> Deserialize<'de> for Resample {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) => {
                let s = s.trim();
                Resample::NAMES.iter().position(|n| n.eq_ignore_ascii_case(s)).map(|i| Resample::ALL[i]).ok_or_else(|| D::Error::custom(format!("unknown ResampleMethod {s:?}")))
            }
            serde_json::Value::Number(n) => {
                n.as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| Resample::ALL.get(n).copied()).ok_or_else(|| D::Error::custom(format!("unknown ResampleMethod {n}")))
            }
            other => Err(D::Error::custom(format!("unexpected ResampleMethod {other}"))),
        }
    }
}

/// `EditorSettings`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EditorSettings {
    pub history_states: i32,
    pub grid_spacing: f32,
    pub grid_subdivisions: i32,
    #[serde(deserialize_with = "nullable")]
    pub grid_color: String,
    #[serde(deserialize_with = "nullable")]
    pub guide_color: String,
    pub checker_size: i32,
    pub show_rulers: bool,
    pub show_grid: bool,
    pub show_guides: bool,
    pub show_selection_edges: bool,
    pub show_slices: bool,
    pub show_notes: bool,
    pub show_count: bool,
    pub show_pixel_grid: bool,
    pub snap: bool,
    pub snap_to_guides: bool,
    pub snap_to_grid: bool,
    pub snap_to_document: bool,
    pub lock_guides: bool,
    pub move_auto_select: bool,
    pub move_auto_select_groups: bool,
    pub move_show_transform_controls: bool,
    #[serde(deserialize_with = "nullable")]
    pub foreground: String,
    #[serde(deserialize_with = "nullable")]
    pub background: String,
    pub default_resample: Resample,
    #[serde(deserialize_with = "strings")]
    pub recent_files: Vec<String>,
    /// Shows the recent files on the start screen as tiles instead of a list.
    pub recent_tiles: bool,
    #[serde(deserialize_with = "strings")]
    pub swatches: Vec<String>,
    /// Command id to key gesture (`"edit.undo"` = `"Ctrl+Z"`). Missing entries use the defaults.
    #[serde(deserialize_with = "shortcuts")]
    pub shortcuts: BTreeMap<String, String>,
    /// A customized toolbar; empty means the default layout.
    #[serde(deserialize_with = "nullable")]
    pub toolbar: Vec<ToolbarGroupLayout>,
    /// Tools removed from the toolbar through Edit Toolbar.
    #[serde(deserialize_with = "strings")]
    pub hidden_tools: Vec<String>,
    #[serde(deserialize_with = "panel_groups")]
    pub panels: Vec<PanelGroupLayout>,
    pub right_dock_width: f64,
    pub right_dock_visible: bool,
    pub toolbar_visible: bool,
    pub toolbar_two_columns: bool,
    pub options_visible: bool,
    pub remember_window_state: bool,
    #[serde(deserialize_with = "nullable")]
    pub window_state: WindowState,
    /// The last format chosen in Export As, as a file extension.
    #[serde(deserialize_with = "nullable")]
    pub export_format: String,
    pub export_jpeg_quality: i32,
    pub export_web_p_quality: i32,
    pub export_web_p_lossless: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            history_states: 50,
            grid_spacing: 64.0,
            grid_subdivisions: 4,
            grid_color: "#80808080".into(),
            guide_color: "#FF00C8FF".into(),
            checker_size: 8,
            show_rulers: true,
            show_grid: false,
            show_guides: true,
            show_selection_edges: true,
            show_slices: true,
            show_notes: true,
            show_count: true,
            show_pixel_grid: true,
            snap: true,
            snap_to_guides: true,
            snap_to_grid: false,
            snap_to_document: true,
            lock_guides: false,
            move_auto_select: false,
            move_auto_select_groups: false,
            move_show_transform_controls: true,
            foreground: "#000000".into(),
            background: "#FFFFFF".into(),
            default_resample: Resample::Bicubic,
            recent_files: Vec::new(),
            recent_tiles: false,
            swatches: Vec::new(),
            shortcuts: BTreeMap::new(),
            toolbar: Vec::new(),
            hidden_tools: Vec::new(),
            panels: Vec::new(),
            right_dock_width: 300.0,
            right_dock_visible: true,
            toolbar_visible: true,
            toolbar_two_columns: true,
            options_visible: true,
            remember_window_state: true,
            window_state: WindowState::default(),
            export_format: ".png".into(),
            export_jpeg_quality: 90,
            export_web_p_quality: 90,
            export_web_p_lossless: false,
        }
    }
}

/// How many recent files are kept (`AddRecentFile`).
pub const MAX_RECENT_FILES: usize = 15;

impl EditorSettings {
    /// Reads settings JSON, such as the C# app's `PhotoEditor.json` (a UTF-8 byte order mark is skipped, as
    /// System.Text.Json does), and normalizes it. A JSON `null` gives the defaults (`Deserialize(...) ?? new
    /// EditorSettings()`).
    pub fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let settings: Option<EditorSettings> = serde_json::from_slice(bytes)?;
        Ok(settings.unwrap_or_default().normalize())
    }

    /// `Normalize`: replaces out of range values read from hand edited or older settings.
    pub fn normalize(mut self) -> Self {
        self.history_states = self.history_states.clamp(5, 1000);
        self.grid_subdivisions = self.grid_subdivisions.clamp(1, 100);
        if !(self.grid_spacing >= 1.0) {
            self.grid_spacing = 64.0;
        }
        self.checker_size = self.checker_size.clamp(2, 64);
        if !(self.right_dock_width >= 0.0) {
            self.right_dock_width = 300.0;
        }
        if self.export_format.is_empty() {
            self.export_format = ".png".into();
        }
        self.export_jpeg_quality = self.export_jpeg_quality.clamp(1, 100);
        self.export_web_p_quality = self.export_web_p_quality.clamp(1, 100);
        self
    }

    /// `AddRecentFile`: moves `path` to the top of the recent files ([`same_file_name`]), keeping 15.
    pub fn add_recent_file(&mut self, path: &str) {
        self.recent_files.retain(|p| !same_file_name(p, path));
        self.recent_files.insert(0, path.to_string());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }
}

/// Whether two paths name the same file: without regard to case where the file system has none (Windows and macOS).
pub fn same_file_name(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) { a.to_lowercase() == b.to_lowercase() } else { a == b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_csharp_class() {
        let s = EditorSettings::default();
        assert_eq!((s.history_states, s.grid_spacing, s.grid_subdivisions, s.checker_size), (50, 64.0, 4, 8));
        assert!(s.show_rulers && !s.show_grid && s.snap && !s.snap_to_grid && s.remember_window_state);
        assert_eq!((s.right_dock_width, s.export_format.as_str()), (300.0, ".png"));
    }

    #[test]
    fn reads_a_file_written_by_the_csharp_app() {
        let json = "\u{feff}{\n  \"HistoryStates\": 2000,\n  \"GridSpacing\": 0,\n  \"ShowRulers\": false,\n  \"DefaultResample\": \"Lanczos\",\n  \"RecentFiles\": [\"C:\\\\a.png\"],\n  \"Shortcuts\": { \"edit.undo\": \"Ctrl+Alt+Z\" },\n  \"Panels\": [ { \"Panels\": [\"layers\"], \"Selected\": \"layers\", \"Collapsed\": false, \"Height\": 2 } ],\n  \"RightDockWidth\": 412.5,\n  \"WindowState\": { \"Location\": { \"IsEmpty\": false, \"X\": 10, \"Y\": 20 }, \"Size\": { \"IsEmpty\": false, \"Width\": 1500, \"Height\": 920 }, \"IsMaximized\": true },\n  \"ExportJpegQuality\": 0,\n  \"Unknown\": 1\n}";
        let s = EditorSettings::parse(json.as_bytes()).unwrap();
        assert_eq!(s.history_states, 1000);
        assert_eq!(s.grid_spacing, 64.0);
        assert!(!s.show_rulers);
        assert_eq!(s.default_resample, Resample::Lanczos);
        assert_eq!(s.recent_files, vec![r"C:\a.png".to_string()]);
        assert_eq!(s.shortcuts.get("edit.undo").map(String::as_str), Some("Ctrl+Alt+Z"));
        assert_eq!(s.panels[0].height, 2.0);
        assert_eq!(s.right_dock_width, 412.5);
        assert_eq!((s.window_state.location.x, s.window_state.size.height, s.window_state.is_maximized), (10, 920, true));
        assert_eq!(s.export_jpeg_quality, 1);
        // Missing keys keep the defaults.
        assert!(s.show_guides);
    }

    #[test]
    fn null_or_broken_settings_give_the_defaults() {
        assert_eq!(EditorSettings::parse(b"null").unwrap(), EditorSettings::default());
        assert!(EditorSettings::parse(b"{").is_err());
        let nulls = EditorSettings::parse(br#"{"RecentFiles":null,"Panels":[null,{"Panels":null}],"ExportFormat":null,"WindowState":null}"#).unwrap();
        assert!(nulls.recent_files.is_empty());
        assert_eq!(nulls.panels, vec![PanelGroupLayout::default()]);
        assert_eq!(nulls.export_format, ".png");
        let lenient = EditorSettings::parse(br#"{"DefaultResample":"lanczos","RecentFiles":["a.png",null],"Shortcuts":{"edit.undo":null}}"#).unwrap();
        assert_eq!(lenient.default_resample, Resample::Lanczos);
        assert_eq!(lenient.recent_files, vec!["a.png".to_string()]);
        assert_eq!(lenient.shortcuts.get("edit.undo").map(String::as_str), Some(""));
        assert_eq!(EditorSettings::parse(br#"{"DefaultResample":1}"#).unwrap().default_resample, Resample::Bilinear);
        assert!(EditorSettings::parse(br#"{"DefaultResample":"Box"}"#).is_err());
    }

    #[test]
    fn writes_the_csharp_names_and_reads_back() {
        let mut s = EditorSettings::default();
        s.window_state = WindowState { location: DrawingPoint::new(5, 6), size: DrawingSize::new(1200, 800), is_maximized: false };
        let text = serde_json::to_string_pretty(&s).unwrap();
        assert!(text.contains("\"ExportWebPQuality\": 90") && text.contains("\"RightDockWidth\"") && text.contains("\"IsEmpty\": false"), "{text}");
        assert_eq!(EditorSettings::parse(text.as_bytes()).unwrap().window_state.size, DrawingSize::new(1200, 800));
    }

    #[test]
    fn kept_in_the_tools_settings_once_saved() {
        use crate::settings::task::TaskSettings;
        let mut task = TaskSettings::default();
        assert_eq!(task.photo_editor_options(), None);
        let json = serde_json::to_value(&task).unwrap();
        assert!(json["ToolsSettings"].get("PhotoEditorOptions").is_none(), "nothing written before the editor saves");

        let mut s = EditorSettings::default();
        s.show_grid = true;
        task.set_photo_editor_options(&s);
        let json = serde_json::to_value(&task).unwrap();
        assert_eq!(json["ToolsSettings"]["PhotoEditorOptions"]["ShowGrid"], true);
        let read: TaskSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read.photo_editor_options(), Some(s));

        let null: TaskSettings = serde_json::from_str(r#"{"ToolsSettings":{"PhotoEditorOptions":null}}"#).unwrap();
        assert_eq!(null.photo_editor_options(), None);
    }

    #[test]
    fn recent_files_move_to_the_top_and_keep_fifteen() {
        let mut s = EditorSettings::default();
        for i in 0..20 {
            s.add_recent_file(&format!("C:\\f{i}.png"));
        }
        assert_eq!(s.recent_files.len(), 15);
        s.add_recent_file("c:\\F10.PNG");
        assert_eq!(s.recent_files[0], "c:\\F10.PNG");
        assert_eq!(s.recent_files.len(), 15);
        // The same file where the file system has no case (Windows and macOS), another one on Linux.
        let same = if cfg!(any(windows, target_os = "macos")) { 1 } else { 2 };
        assert_eq!(s.recent_files.iter().filter(|p| p.to_lowercase() == "c:\\f10.png").count(), same);
        s.add_recent_file("c:\\F10.PNG");
        assert_eq!(s.recent_files.iter().filter(|p| *p == "c:\\F10.PNG").count(), 1);
    }

    #[test]
    fn empty_points_and_sizes_say_so_as_csharp_writes_them() {
        let written = serde_json::to_value(WindowState::default()).unwrap();
        assert_eq!(written["Location"], serde_json::json!({"IsEmpty": true, "X": 0, "Y": 0}));
        assert_eq!(written["Size"], serde_json::json!({"IsEmpty": true, "Width": 0, "Height": 0}));
        let read: WindowState = serde_json::from_value(written).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap()["Size"]["IsEmpty"], true);
        assert_eq!(serde_json::to_value(DrawingPoint::new(3, 0)).unwrap()["IsEmpty"], false);
    }
}
