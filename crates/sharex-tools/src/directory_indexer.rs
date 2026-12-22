//! Directory indexer (`legacy/ShareX.Tools/Tools/DirectoryIndexer`): scan a folder tree and
//! render it as text, HTML, XML or JSON.
//!
//! This is the tool's logic only, no window. The port follows `Indexer.cs` and its four
//! subclasses (`IndexerText.cs`, `IndexerHtml.cs`, `IndexerXml.cs`, `IndexerJson.cs`),
//! `IndexerSettings.cs`, `FolderInfo.cs`, `Enums.cs`, `HtmlHelper.cs` and the view model
//! (`DirectoryIndexerViewModel.cs`):
//!
//! - [`IndexerSettings`] carries the settings with legacy's `[DefaultValue]` defaults, and
//!   [`index`] is `Indexer.Index`: it scans the folder into the tree that
//!   `Indexer.GetFolderInfo` and `FolderInfo.Update` build (sub folders, byte sizes, file and
//!   folder totals, hidden entries skipped, depth limited) and renders it with the formatter
//!   the settings pick.
//! - [`IndexerOutput`] is `Enums.cs`'s `IndexerOutput`; [`output_choices`] is the view model's
//!   output list with each choice's file extension, and [`suggested_file_name`] is its
//!   "Index for {folder}" save name.
//! - Sizes are legacy's `NumberExtensions.ToSizeString`: decimal or binary units, two decimal
//!   places, the unit picked by `floor(log(size, bytes))`, and rounding half away from zero on
//!   the exact binary value, which is what .NET's custom `0.00` format does (Rust's `{:.2}`
//!   rounds ties to even and would give `1.12 KB` where legacy gives `1.13 KB` for 1125 bytes).
//!   The HTML folder summary formats counts with the `{0:n0}` group separators.
//! - The HTML style is legacy's embedded `IndexerDefault.css`, and a custom CSS file replaces
//!   it under the same conditions legacy checks (`UseCustomCSSFile`, a non-empty path, the file
//!   existing).
//!
//! Deliberate differences from legacy, each forced by the platform or by stable Rust, all
//! small enough to keep until someone misses them:
//!
//! - Line endings. Legacy's `StringBuilder.AppendLine` uses `Environment.NewLine` (LF on Linux
//!   and macOS, CRLF on Windows) and Newtonsoft's indented JSON does the same; .NET's `XmlWriter`
//!   always writes CRLF, and the `<style>` wrapper in `IndexerHtml.GetCssStyle` hardcodes CRLF.
//!   The port writes LF for text and JSON (what legacy does on Linux and macOS) and CRLF for
//!   XML and inside the `<style>` wrapper (legacy's constants), so legacy's Windows text and
//!   JSON output differs only in line endings.
//! - Name sorting. Legacy sorts with the process culture's `String.CompareTo`; the port sorts
//!   with the ICU root collation, which .NET's culture comparison uses: whole names compare
//!   case-insensitively, whitespace and punctuation sort before digits before letters (so `_a`
//!   and `~x` sort before `1`), accented letters sort with their base letter, other scripts in
//!   their own order, and a name that is a pure case variant of another sorts its lowercase
//!   first. A culture whose collation differs from the root (Swedish `ä` after `z`, for one) is
//!   not followed.
//! - Count grouping and the footer timestamps use the invariant culture's comma and the exact
//!   `yyyy-MM-dd 'at' HH:mm:ss 'UTC'` shape, whatever the process locale is.
//! - An entry that cannot be stat'ed while scanning (a broken symlink, a file deleted between
//!   listing and stat) is skipped, where legacy surfaces .NET's error. A folder the process may
//!   not read is still an empty node, like legacy's `catch (UnauthorizedAccessException)`.
//! - A symlinked folder that points back at a folder already being scanned is listed but not
//!   descended into; legacy follows every symlink, so such a loop ends in a stack overflow.
//! - Characters XML 1.0 does not allow (control characters other than tab and line breaks, and
//!   U+FFFE and U+FFFF) are dropped: .NET's `XmlWriter` refuses them, which ends the whole index
//!   in an error.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sharex_l10n::{tools as s, tr};
use chrono::{DateTime, Utc};

/// `Links.Website` (`legacy/ShareX.HelpersLib/Links.cs`), where both footers point.
pub const WEBSITE: &str = "https://getsharex.com";

/// The C# app's embedded style sheet (`ShareX.Tools.DirectoryIndexer.IndexerDefault.css`), embedded at compile time.
const DEFAULT_CSS: &str = include_str!("../assets/IndexerDefault.css");

/// `Enums.cs`'s `IndexerOutput`: which formatter `Indexer.Index` dispatches to. The order is
/// legacy's declaration order; the window lists the choices in its own order
/// ([`output_choices`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexerOutput {
    Txt,
    Html,
    Xml,
    Json,
}

impl Default for IndexerOutput {
    /// `IndexerSettings.Output`'s `[DefaultValue(IndexerOutput.Html)]`.
    fn default() -> Self {
        IndexerOutput::Html
    }
}

/// `IndexerSettings.cs`: the settings the window edits, with legacy's `[DefaultValue]` defaults
/// as the [`Default`] implementation. Every field is used the way the legacy property of the
/// same name is.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexerSettings {
    /// Indexer output type.
    pub output: IndexerOutput,
    /// Don't index hidden folders.
    pub skip_hidden_folders: bool,
    /// Don't index hidden files.
    pub skip_hidden_files: bool,
    /// Index only folders and skip files.
    pub skip_files: bool,
    /// Maximum folder depth level for indexing. 0 means unlimited.
    pub max_depth_level: i32,
    /// Write folder and file size.
    pub show_size_info: bool,
    /// Add footer information to show application and generated time.
    pub add_footer: bool,
    /// Padding text to show indentation in the folder hierarchy (text output).
    pub indentation_text: String,
    /// Adds empty line after folders (text output).
    pub add_empty_line_after_folders: bool,
    /// Use custom Cascading Style Sheet file (HTML output).
    pub use_custom_css_file: bool,
    /// Display the path for each subfolder (HTML output).
    pub display_path: bool,
    /// Limit the display path to the selected root folder. Must have `display_path` enabled.
    pub display_path_limited: bool,
    /// Custom Cascading Style Sheet file path (HTML output).
    pub custom_css_file_path: String,
    /// Folder/file information (name, size etc.) written as attribute (XML output).
    pub use_attribute: bool,
    /// Creates parseable but longer json output.
    pub create_parseable_json: bool,
    /// Legacy's `BinaryUnits` field: sizes in KiB-style units instead of KB-style ones. It is a
    /// plain field in legacy (not a settings property) and defaults to false.
    pub binary_units: bool,
}

impl Default for IndexerSettings {
    /// The `[DefaultValue]` attributes in `IndexerSettings.cs`, applied by legacy's
    /// `ApplyDefaultPropertyValues` in the constructor.
    fn default() -> Self {
        IndexerSettings {
            output: IndexerOutput::Html,
            skip_hidden_folders: true,
            skip_hidden_files: true,
            skip_files: false,
            max_depth_level: 0,
            show_size_info: true,
            add_footer: true,
            indentation_text: "|___".to_string(),
            add_empty_line_after_folders: false,
            use_custom_css_file: false,
            display_path: false,
            display_path_limited: false,
            custom_css_file_path: String::new(),
            use_attribute: true,
            create_parseable_json: true,
            binary_units: false,
        }
    }
}

/// `DirectoryIndexerViewModel`'s `IndexerOutputChoice` record: one row of the window's output
/// dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexerOutputChoice {
    /// The label the dropdown shows.
    pub name: &'static str,
    /// The output it selects.
    pub value: IndexerOutput,
    /// The extension the Save dialog suggests for it.
    pub extension: &'static str,
}

/// `DirectoryIndexerViewModel.OutputChoices`, in the window's order: HTML, Text, XML, JSON, with
/// the extension `SaveAsAsync` suggests for each.
pub fn output_choices() -> [IndexerOutputChoice; 4] {
    [
        IndexerOutputChoice {
            name: "HTML",
            value: IndexerOutput::Html,
            extension: "html",
        },
        IndexerOutputChoice {
            // Localization.Strings.DirectoryIndexerViewModel_Text
            name: "Text",
            value: IndexerOutput::Txt,
            extension: "txt",
        },
        IndexerOutputChoice {
            name: "XML",
            value: IndexerOutput::Xml,
            extension: "xml",
        },
        IndexerOutputChoice {
            name: "JSON",
            value: IndexerOutput::Json,
            extension: "json",
        },
    ]
}

/// `DirectoryIndexerViewModel.SaveAsAsync`'s suggested file name: "Index for {folder}", where
/// the folder is the path with its trailing directory separators trimmed (`Path.GetFileName` of
/// `FolderPath.TrimEnd(...)`), so "/tmp/root/" suggests "Index for root". The extension comes
/// from the selected [`IndexerOutputChoice`].
pub fn suggested_file_name(folder_path: &str) -> String {
    let windows = std::env::consts::OS == "windows";
    let trimmed = folder_path.trim_end_matches(|c| c == '/' || (windows && c == '\\'));
    format!("Index for {}", get_file_name(trimmed))
}

/// `Indexer.Index`: scan `folder_path` and render it with the formatter the settings pick.
///
/// The scan follows legacy exactly: folders and files are enumerated per level down to
/// `max_depth_level` (0 is unlimited), hidden entries are skipped when the settings say so,
/// files are sorted by name as they are read and folders by name after the recursion, and
/// sizes and totals are summed bottom-up. Errors surface like legacy's exceptions: a folder
/// that does not exist (or cannot be listed for a reason other than permissions) is an error
/// the window shows, while a folder the process may not read is an empty node.
pub fn index(folder_path: &str, settings: &IndexerSettings) -> Result<String> {
    match settings.output {
        IndexerOutput::Html => index_html(folder_path, settings),
        IndexerOutput::Txt => index_text(folder_path, settings),
        IndexerOutput::Xml => index_xml(folder_path, settings),
        IndexerOutput::Json => index_json(folder_path, settings),
    }
}

/// `FolderInfo.cs`'s `FileInfo` half of the tree: a file's name and length in bytes. Legacy
/// keeps the whole `System.IO.FileInfo`; only these two members are read.
struct FileInfo {
    name: String,
    length: i64,
}

/// `FolderInfo.cs`: one folder node of the scanned tree.
struct FolderInfo {
    /// The path this node was scanned from, as `.NET`'s `FolderPath` keeps it: the caller's
    /// string for the root, `FullName`-style joins below it.
    folder_path: String,
    files: Vec<FileInfo>,
    folders: Vec<FolderInfo>,
    /// Sum of the sizes of everything below, filled by [`FolderInfo::update`].
    size: i64,
    total_file_count: usize,
    total_folder_count: usize,
}

impl FolderInfo {
    fn new(folder_path: &str) -> Self {
        FolderInfo {
            folder_path: folder_path.to_string(),
            files: Vec::new(),
            folders: Vec::new(),
            size: 0,
            total_file_count: 0,
            total_folder_count: 0,
        }
    }

    /// `FolderInfo.FolderName`: `Path.GetFileName` of the folder path.
    fn folder_name(&self) -> &str {
        get_file_name(&self.folder_path)
    }

    /// `FolderInfo.IsEmpty`: no files and no folders anywhere below.
    fn is_empty(&self) -> bool {
        self.total_file_count == 0 && self.total_folder_count == 0
    }

    /// `FolderInfo.Update`: recurse first, then sort the sub folders by name (the same culture
    /// comparison the file sort uses) and sum sizes and counts bottom-up.
    fn update(&mut self) {
        for folder in &mut self.folders {
            folder.update();
        }
        self.folders
            .sort_by(|a, b| compare_dotnet(a.folder_name(), b.folder_name()));
        self.size = self.folders.iter().map(|folder| folder.size).sum::<i64>()
            + self.files.iter().map(|file| file.length).sum::<i64>();
        self.total_file_count = self.files.len()
            + self
                .folders
                .iter()
                .map(|folder| folder.total_file_count)
                .sum::<usize>();
        self.total_folder_count = self.folders.len()
            + self
                .folders
                .iter()
                .map(|folder| folder.total_folder_count)
                .sum::<usize>();
    }
}

/// `Indexer.GetFolderInfo`: scan `folder_path` at `level`, recursing while
/// `max_depth_level == 0 || level < max_depth_level`. Deeper folders still appear as empty
/// nodes; only their contents are not read.
///
/// `ancestors` holds the canonical paths of the folders currently being scanned, so a symlinked
/// sub folder that points back at one of them can be recognised and not descended into.
fn get_folder_info(
    folder_path: &str,
    settings: &IndexerSettings,
    level: i32,
    ancestors: &mut Vec<PathBuf>,
) -> Result<FolderInfo> {
    let mut folder_info = FolderInfo::new(folder_path);

    if settings.max_depth_level == 0 || level < settings.max_depth_level {
        let entries = match fs::read_dir(folder_path) {
            Ok(entries) => entries,
            // Legacy's catch (UnauthorizedAccessException) leaves the folder with whatever was
            // gathered, which at this point is nothing.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(folder_info)
            }
            Err(error) => {
                let description = if error.kind() == io::ErrorKind::NotFound {
                    // .NET's DirectoryNotFoundException, which is what escaping Index looks
                    // like for a missing folder.
                    format!("Could not find a part of the path '{folder_path}'")
                } else {
                    // The path is a file, the name is too long, ...: a scan failure, not a
                    // missing folder, so do not claim one.
                    format!("Could not scan the folder '{folder_path}'")
                };
                return Err(error).with_context(move || description);
            }
        };

        // The canonical path lets a symlink below be recognised when it points back here.
            let hidden = crate::sys::is_hidden(&name, &listed);
            // .NET classifies a symlink by its target. The others keep what the listing already
            // says: asking again would open every file.
            let metadata = if is_symlink {
                let Ok(target) = fs::metadata(entry.path()) else { continue };
                target
            } else {
                listed
            };
        let canonical =
            fs::canonicalize(folder_path).unwrap_or_else(|_| PathBuf::from(folder_path));
        ancestors.push(canonical);

        for entry in entries.flatten() {
            // A broken symlink or a file deleted between listing and stat is skipped. See the
            // module docs for why the port does not fail.
            let Ok(listed) = entry.metadata() else { continue };
            let is_symlink = listed.file_type().is_symlink();
            let name = entry.file_name().to_string_lossy().into_owned();

            if metadata.is_dir() {
                if settings.skip_hidden_folders && hidden {
                    continue;
                }
                let sub_path = entry.path().to_string_lossy().into_owned();
                // Deliberate difference from legacy: a symlinked folder whose target is a
                // folder already being scanned (an ancestor, this folder included) is listed
                // but not descended into. Legacy follows every symlink, so such a loop ends
                // in a stack overflow.
                if is_symlink
                    && fs::canonicalize(&sub_path).is_ok_and(|target| ancestors.contains(&target))
                {
                    folder_info.folders.push(FolderInfo::new(&sub_path));
                    continue;
                }
                let sub_folder_info = get_folder_info(&sub_path, settings, level + 1, ancestors)?;
                folder_info.folders.push(sub_folder_info);
            } else if !settings.skip_files {
                if settings.skip_hidden_files && hidden {
                    continue;
                }
                folder_info.files.push(FileInfo {
                    name,
                    length: metadata.len() as i64,
                });
            }
        }
        ancestors.pop();

        // Legacy sorts the files while enumerating them; folders are sorted in Update.
        folder_info
            .files
            .sort_by(|a, b| compare_dotnet(&a.name, &b.name));
    }

    Ok(folder_info)
}

/// `IndexerText.Index`: the whole tree as indented text, plus the footer when asked.
fn index_text(folder_path: &str, settings: &IndexerSettings) -> Result<String> {
    let mut ancestors = Vec::new();
    let mut folder_info = get_folder_info(folder_path, settings, 0, &mut ancestors)?;
    folder_info.update();

    let mut content: Vec<String> = Vec::new();
    index_folder_text(&mut content, &folder_info, settings, 0);
    // StringBuilder.AppendLine per row and one Trim() at the end: the content has no trailing
    // line ending, exactly like legacy's `sbContent.ToString().Trim()`.
    let index = content.join("\n").trim().to_string();

    let mut result = index;
    if settings.add_footer {
        let footer = text_footer();
        result.push('\n');
        result.push_str(&"_".repeat(footer.chars().count()));
        result.push('\n');
        result.push_str(&footer);
    }
    Ok(result.trim().to_string())
}

/// `IndexerText.IndexFolder`: the folder row, then each sub folder's block (with the empty line
/// first when `AddEmptyLineAfterFolders` is set), then this folder's files.
fn index_folder_text(
    content: &mut Vec<String>,
    dir: &FolderInfo,
    settings: &IndexerSettings,
    level: usize,
) {
    content.push(text_folder_name_row(dir, settings, level));

    for sub in &dir.folders {
        if settings.add_empty_line_after_folders {
            content.push(String::new());
        }
        index_folder_text(content, sub, settings, level + 1);
    }

    if !dir.files.is_empty() {
        if settings.add_empty_line_after_folders {
            content.push(String::new());
        }
        for file in &dir.files {
            content.push(text_file_name_row(file, settings, level + 1));
        }
    }
}

/// `IndexerText.GetFolderNameRow`: indentation, folder name, and the size when it is positive
/// (legacy checks `dir.Size > 0` here, so an empty folder shows no size).
fn text_folder_name_row(dir: &FolderInfo, settings: &IndexerSettings, level: usize) -> String {
    let mut row = format!(
        "{}{}",
        settings.indentation_text.repeat(level),
        dir.folder_name()
    );
    if settings.show_size_info && dir.size > 0 {
        row.push_str(&format!(
            " [{}]",
            to_size_string(dir.size, settings.binary_units, 2)
        ));
    }
    row
}

/// `IndexerText.GetFileNameRow`: indentation, file name and always the size (a zero-byte file
/// shows "0 B", unlike a folder).
fn text_file_name_row(file: &FileInfo, settings: &IndexerSettings, level: usize) -> String {
    let mut row = format!("{}{}", settings.indentation_text.repeat(level), file.name);
    if settings.show_size_info {
        row.push_str(&format!(
            " [{}]",
            to_size_string(file.length, settings.binary_units, 2)
        ));
    }
    row
}

/// `IndexerText.GetFooter`, `Localization.Strings.IndexerText_Generated_by`: the application,
/// the UTC generation time and the website, one line.
fn text_footer() -> String {
    let text = fill(tr(s::IndexerText_Generated_by), 0, &format_utc_timestamp(Utc::now()));
    fill(&text, 1, WEBSITE)
}

/// `IndexerHtml.Index`: the full document, from `<!DOCTYPE html>` to `</html>`.
fn index_html(folder_path: &str, settings: &IndexerSettings) -> Result<String> {
    let mut lines: Vec<String> = Vec::new();
    lines.push("<!DOCTYPE html>".to_string());
    lines.push("<html>".to_string());
    lines.push("<head>".to_string());
    lines.push("<meta charset=\"UTF-8\">".to_string());
    lines.push("<meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\">".to_string());
    // The title names the path as it was passed in, before the full path is taken below.
    lines.push(format!(
        "<title>{}</title>",
        html_encode(&fill(tr(s::DirectoryIndexerViewModel_Index_for), 0, get_file_name(folder_path)))
    ));
    lines.push(get_css_style(settings)?);
    lines.push("</head>".to_string());
    lines.push("<body>".to_string());

    // Path.GetFullPath(folderPath).TrimEnd('\\'): the tree is built from the absolute path, and
    // DisplayPathLimited trims displayed paths to after the last backslash of that path, which
    // on Unix (where '\\' is not a separator) is a no-op. Legacy behaves the same way.
    let full_path = get_full_path(folder_path);
    let full_path = trim_separators(&full_path);
    let pre_path_trim = full_path.rfind('\\').map_or(0, |index| index + 1);

    let mut ancestors = Vec::new();
    let mut folder_info = get_folder_info(full_path, settings, 0, &mut ancestors)?;
    folder_info.update();

    let mut content: Vec<String> = Vec::new();
    index_folder_html(&mut content, &folder_info, settings, 0, pre_path_trim);
/// `TrimEnd('\\')`, but the root of a drive keeps its separator: `C:` is the current folder of that drive.
fn trim_separators(full_path: &str) -> &str {
    let trimmed = full_path.trim_end_matches('\\');
    if trimmed.ends_with(':') { &full_path[..full_path.len().min(trimmed.len() + 1)] } else { trimmed }
}

    lines.push(content.join("\n").trim().to_string());

    if settings.add_footer {
        lines.push(format!("<div>{}</div>", html_footer()));
    }
    lines.push("</body>".to_string());
    lines.push("</html>".to_string());

    Ok(lines.join("\n").trim().to_string())
}

/// `IndexerHtml.IndexFolder`: the heading row, the border div, this folder's files as a list,
/// then each sub folder's block inside it.
fn index_folder_html(
    content: &mut Vec<String>,
    dir: &FolderInfo,
    settings: &IndexerSettings,
    level: usize,
    pre_path_trim: usize,
) {
    content.push(html_folder_name_row(dir, settings, level, pre_path_trim));

    let div_class = if level > 0 {
        "FolderBorder"
    } else {
        "MainFolderBorder"
    };
    content.push(format!("<div class=\"{div_class}\">"));

    if !dir.files.is_empty() {
        content.push("<ul>".to_string());
        for file in &dir.files {
            content.push(html_file_name_row(file, settings));
        }
        content.push("</ul>".to_string());
    }

    for sub in &dir.folders {
        index_folder_html(content, sub, settings, level + 1, pre_path_trim);
    }

    content.push("</div>".to_string());
}

/// `IndexerHtml.GetFolderNameRow`: the heading with the encoded path title, and for a folder
/// that is not empty the summary span "size (N files, M folders)" encoded inside it.
fn html_folder_name_row(
    dir: &FolderInfo,
    settings: &IndexerSettings,
    level: usize,
    pre_path_trim: usize,
) -> String {
    let mut folder_name_row = String::new();
    if !dir.is_empty() {
        if settings.show_size_info {
            folder_name_row.push_str(&to_size_string(dir.size, settings.binary_units, 2));
            folder_name_row.push(' ');
        }
        folder_name_row.push('(');
        if dir.total_file_count > 0 {
            folder_name_row.push_str(&count_text(dir.total_file_count, false));
        }
        if dir.total_folder_count > 0 {
            if dir.total_file_count > 0 {
                folder_name_row.push_str(", ");
            }
            folder_name_row.push_str(&count_text(dir.total_folder_count, true));
        }
        folder_name_row.push(')');
        // HtmlHelper.Tag: the span's content is HTML-encoded.
        folder_name_row = format!(
            " <span class=\"FolderInfo\">{}</span>",
            html_encode(&folder_name_row)
        );
    }

    let path_title = if settings.display_path {
        if settings.display_path_limited {
            dir.folder_path
                .get(pre_path_trim..)
                .unwrap_or(&dir.folder_path)
        } else {
            &dir.folder_path
        }
    } else {
        dir.folder_name()
    };

    // (level + 1).Clamp(1, 6): the heading ranks with the folder depth, capped at h6.
    let heading = (level + 1).clamp(1, 6);
    format!(
        "<h{heading}>{}{}</h{heading}>",
        html_encode(path_title),
        folder_name_row
    )
}

/// `IndexerHtml.GetFileNameRow`: one list item with the encoded name and the size span.
fn html_file_name_row(file: &FileInfo, settings: &IndexerSettings) -> String {
    if settings.show_size_info {
        format!(
            "<li>{} <span class=\"FileSize\">{}</span></li>",
            html_encode(&file.name),
            to_size_string(file.length, settings.binary_units, 2)
        )
    } else {
        format!("<li>{}</li>", html_encode(&file.name))
    }
}

/// `IndexerHtml.GetFooter`, `Localization.Strings.IndexerHtml_Generated_by_on`: the link back to
/// the website and the UTC generation time, one line.
fn html_footer() -> String {
    let link = format!("<a href=\"{WEBSITE}\">ShareX Directory Indexer</a>");
    fill(&fill(tr(s::IndexerHtml_Generated_by_on), 0, &link), 1, &format_utc_timestamp(Utc::now()))
}

/// `IndexerHtml.GetCssStyle`: the custom style sheet when the settings ask for one and it
/// exists, the embedded default otherwise. The wrapper's CRLF is legacy's hardcoded one.
fn get_css_style(settings: &IndexerSettings) -> Result<String> {
    let css = if settings.use_custom_css_file
        && !settings.custom_css_file_path.is_empty()
        && Path::new(&settings.custom_css_file_path).is_file()
    {
        // As `File.ReadAllText`: without the byte order mark, and with bad bytes replaced.
        let bytes = fs::read(&settings.custom_css_file_path)?;
        String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned()
    } else {
        DEFAULT_CSS.to_string()
    };
    Ok(format!("<style type=\"text/css\">\r\n{css}\r\n</style>"))
}

/// `IndexerXml.Index`: `XmlWriter` output with UTF-8 (no BOM), `ConformanceLevel.Document` and
/// `Indent = true`, which is the declaration line, two-space indentation and CRLF newlines that
/// this formatter reproduces.
fn index_xml(folder_path: &str, settings: &IndexerSettings) -> Result<String> {
    let mut ancestors = Vec::new();
    let mut folder_info = get_folder_info(folder_path, settings, 0, &mut ancestors)?;
    folder_info.update();

    // XmlWriterSettings { Encoding = new UTF8Encoding(false), ConformanceLevel = Document,
    // Indent = true }: the declaration .NET writes for that setup, exactly.
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    xml_folder(&mut out, &folder_info, settings, 0);
    Ok(out)
}

/// One `XmlWriter.WriteElementString` call: the text inline, or a self-closed `<Name />` when
/// the escaped content is empty, which is how XmlWriter renders an element with no content.
fn write_xml_text_element(out: &mut String, indent: &str, tag: &str, text: &str) {
    if text.is_empty() {
        out.push_str(&format!("\r\n{indent}<{tag} />"));
    } else {
        out.push_str(&format!("\r\n{indent}<{tag}>{text}</{tag}>"));
    }
}

/// `IndexerXml.IndexFolder`: one `Folder` element with its name and size (as attributes or as
/// child elements per `UseAttribute`), then `Files`, then `Folders`. An empty folder with
/// attributes is a self-closing tag; the size is only written for folders that are not empty.
///
/// `depth` is the XmlWriter depth of this Folder element: its `Files`/`Folders` containers sit
/// one level in, their entries one further, and a sub folder (inside its `Folders` container)
/// two levels in.
fn xml_folder(out: &mut String, dir: &FolderInfo, settings: &IndexerSettings, depth: usize) {
    let folder_indent = "  ".repeat(depth);
    let container_indent = "  ".repeat(depth + 1);
    let entry_indent = "  ".repeat(depth + 2);
    let file_child_indent = "  ".repeat(depth + 3);
    let folder_name = dir.folder_name();

    if settings.use_attribute {
        let mut tag = format!(
            "{folder_indent}<Folder Name=\"{}\"",
            xml_escape_attribute(folder_name)
        );
        if settings.show_size_info && !dir.is_empty() {
            tag.push_str(&format!(
                " Size=\"{}\"",
                xml_escape_attribute(&to_size_string(dir.size, settings.binary_units, 2))
            ));
        }
        out.push_str("\r\n");
        out.push_str(&tag);
        if dir.files.is_empty() && dir.folders.is_empty() {
            // .NET writes empty elements with a space before the slash: <Folder Name="x" />.
            out.push_str(" />");
            return;
        }
        out.push('>');
    } else {
        out.push_str(&format!("\r\n{folder_indent}<Folder>"));
        write_xml_text_element(
            out,
            &container_indent,
            "Name",
            &xml_escape_text(folder_name),
        );
        if settings.show_size_info && !dir.is_empty() {
            write_xml_text_element(
                out,
                &container_indent,
                "Size",
                &xml_escape_text(&to_size_string(dir.size, settings.binary_units, 2)),
            );
        }
    }

    if !dir.files.is_empty() {
        out.push_str(&format!("\r\n{container_indent}<Files>"));
        for file in &dir.files {
            if settings.use_attribute {
                let mut tag = format!(
                    "\r\n{entry_indent}<File Name=\"{}\"",
                    xml_escape_attribute(&file.name)
                );
                if settings.show_size_info {
                    tag.push_str(&format!(
                        " Size=\"{}\"",
                        xml_escape_attribute(&to_size_string(
                            file.length,
                            settings.binary_units,
                            2
                        ))
                    ));
                }
                tag.push_str(" />");
                out.push_str(&tag);
            } else {
                out.push_str(&format!("\r\n{entry_indent}<File>"));
                write_xml_text_element(
                    out,
                    &file_child_indent,
                    "Name",
                    &xml_escape_text(&file.name),
                );
                if settings.show_size_info {
                    write_xml_text_element(
                        out,
                        &file_child_indent,
                        "Size",
                        &xml_escape_text(&to_size_string(file.length, settings.binary_units, 2)),
                    );
                }
                out.push_str(&format!("\r\n{entry_indent}</File>"));
            }
        }
        out.push_str(&format!("\r\n{container_indent}</Files>"));
    }

    if !dir.folders.is_empty() {
        out.push_str(&format!("\r\n{container_indent}<Folders>"));
        for sub in &dir.folders {
            xml_folder(out, sub, settings, depth + 2);
        }
        out.push_str(&format!("\r\n{container_indent}</Folders>"));
    }

    out.push_str(&format!("\r\n{folder_indent}</Folder>"));
}

/// `IndexerJson.Index`: Newtonsoft.Json's `Formatting.Indented`, which is two-space indentation
/// and one member per line, reproduced here so the exact output (including the "simple" mode's
/// duplicate-friendly property names) comes out byte for byte.
fn index_json(folder_path: &str, settings: &IndexerSettings) -> Result<String> {
    let mut ancestors = Vec::new();
    let mut folder_info = get_folder_info(folder_path, settings, 0, &mut ancestors)?;
    folder_info.update();

    let mut out = String::from("{");
    if settings.create_parseable_json {
        json_folder_parseable(&mut out, &folder_info, settings, 1);
    } else {
        json_folder_simple(&mut out, &folder_info, 1);
    }
    out.push('\n');
    out.push('}');
    Ok(out)
}

/// Newtonsoft's line break and indentation in indented output, before a member or element
/// (`member_sep`) and before a closing bracket (`json_close`).
fn json_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn json_member_sep(out: &mut String, level: usize, first: bool) {
    if !first {
        out.push(',');
    }
    out.push('\n');
    json_indent(out, level);
}

fn json_close(out: &mut String, level: usize, close: char) {
    out.push('\n');
    json_indent(out, level);
    out.push(close);
}

/// `IndexerJson.IndexFolderParseable`: `Name`, then `Size` when sizes are shown (for empty
/// folders too, which is legacy's behavior here), then the `Folders` and `Files` arrays when
/// they are not empty.
fn json_folder_parseable(
    out: &mut String,
    dir: &FolderInfo,
    settings: &IndexerSettings,
    level: usize,
) {
    json_member_sep(out, level, true);
    out.push_str("\"Name\": ");
    out.push_str(&json_string(dir.folder_name()));

    if settings.show_size_info {
        json_member_sep(out, level, false);
        out.push_str("\"Size\": ");
        out.push_str(&json_string(&to_size_string(
            dir.size,
            settings.binary_units,
            2,
        )));
    }

    if !dir.folders.is_empty() {
        json_member_sep(out, level, false);
        out.push_str("\"Folders\": [");
        let element_level = level + 1;
        let mut element_first = true;
        for sub in &dir.folders {
            json_member_sep(out, element_level, element_first);
            out.push('{');
            json_folder_parseable(out, sub, settings, element_level + 1);
            json_close(out, element_level, '}');
            element_first = false;
        }
        json_close(out, level, ']');
    }

    if !dir.files.is_empty() {
        json_member_sep(out, level, false);
        out.push_str("\"Files\": [");
        let element_level = level + 1;
        let mut element_first = true;
        for file in &dir.files {
            json_member_sep(out, element_level, element_first);
            out.push('{');
            json_member_sep(out, element_level + 1, true);
            out.push_str("\"Name\": ");
            out.push_str(&json_string(&file.name));
            if settings.show_size_info {
                json_member_sep(out, element_level + 1, false);
                out.push_str("\"Size\": ");
                out.push_str(&json_string(&to_size_string(
                    file.length,
                    settings.binary_units,
                    2,
                )));
            }
            json_close(out, element_level, '}');
            element_first = false;
        }
        json_close(out, level, ']');
    }
}

/// `IndexerJson.IndexFolderSimple`: the folder is one property whose name is the folder name
/// and whose array holds each sub folder as an object followed by each file name. Folder names
/// are not unique in general, so duplicate property names are written as they come, like
/// Newtonsoft's writer does. A folder with nothing in it is an empty array, written inline.
fn json_folder_simple(out: &mut String, dir: &FolderInfo, level: usize) {
    json_member_sep(out, level, true);
    out.push_str(&json_string(dir.folder_name()));
    if dir.folders.is_empty() && dir.files.is_empty() {
        out.push_str(": []");
        return;
    }
    out.push_str(": [");
    let element_level = level + 1;
    let mut element_first = true;
    for sub in &dir.folders {
        json_member_sep(out, element_level, element_first);
        out.push('{');
        json_folder_simple(out, sub, element_level + 1);
        json_close(out, element_level, '}');
        element_first = false;
    }
    for file in &dir.files {
        json_member_sep(out, element_level, element_first);
        out.push_str(&json_string(&file.name));
        element_first = false;
    }
    json_close(out, level, ']');
}

/// `Localization.Strings.IndexerHtml_One_file` / `File_count` / `One_folder` / `Folder_count`:
/// "{0:n0} file", "{0:n0} files", "{0:n0} folder", "{0:n0} folders".
fn count_text(count: usize, folders: bool) -> String {
    let text = tr(match (folders, count == 1) {
        (false, true) => s::IndexerHtml_One_file,
        (false, false) => s::IndexerHtml_File_count,
        (true, true) => s::IndexerHtml_One_folder,
        (true, false) => s::IndexerHtml_Folder_count,
    });
    fill(text, 0, &format_count_n0(count))
}

/// `string.Format` for one argument: `value` in place of `{index}` or `{index:format}`. The value is already formatted
/// the way the catalogs' formats ask for (`n0`, and one shape of time).
fn fill(text: &str, index: usize, value: &str) -> String {
    let start = format!("{{{index}");
    text.find(&start)
        .and_then(|at| {
            let end = at + text[at..].find('}')?;
            Some(format!("{}{value}{}", &text[..at], &text[end + 1..]))
        })
        .unwrap_or_else(|| text.to_string())
}

/// .NET's `N0` standard numeric format: the number in groups of three separated by the
/// invariant culture's comma.
fn format_count_n0(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.char_indices() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// `NumberExtensions.ToSizeString`: "N B" below the unit step, otherwise the size divided by
/// `bytes^place` with `decimal_places` fixed decimals (clamped to 0..=3, legacy's clamp) and
/// the matching suffix.
fn to_size_string(size: i64, binary: bool, decimal_places: i32) -> String {
    const SUFFIX_DECIMAL: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    const SUFFIX_BINARY: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];

    let bytes: i64 = if binary { 1024 } else { 1000 };
    if size < bytes {
        // Math.Max(size, 0) + " B": a negative size shows as "0 B".
        return format!("{} B", size.max(0));
    }

    // (int)Math.Floor(Math.Log(size, bytes)), which .NET computes as ln(size) / ln(bytes).
    let place = ((size as f64).ln() / (bytes as f64).ln()).floor();
    // 1..=6 for every i64 that passes the check above; the clamp only keeps the suffix lookup
    // from panicking on a libm rounding oddity.
    let place = place.clamp(0.0, 6.0) as i32;
    let num = (size as f64) / (bytes as f64).powi(place);
    let suffix = if binary {
        SUFFIX_BINARY[place as usize]
    } else {
        SUFFIX_DECIMAL[place as usize]
    };

    format!(
        "{} {}",
        format_decimal_fixed(num, decimal_places.clamp(0, 3) as u32),
        suffix
    )
}

/// .NET's custom fixed-point format (`NumberExtensions.ToDecimalString`'s `"0.00"`): the exact
/// binary value of `number` with `decimals` digits after the point, ties rounded away from
/// zero. `number` is never negative here, and Rust's `{:.prec$}` is not used because it rounds
/// ties to even (1.125 would print "1.12" where .NET prints "1.13").
fn format_decimal_fixed(number: f64, decimals: u32) -> String {
    // number == mantissa * 2^exponent, exactly.
    let bits = number.to_bits();
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, exponent) = if raw_exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), raw_exponent - 1075)
    };

    // scaled == number * 10^decimals; round it half away from zero on the exact value.
    let scale = 10u128.pow(decimals);
    let scaled = (mantissa as u128) * scale;
    let quotient = if exponent >= 0 || -exponent >= 100 {
        // A number at or beyond 2^53 * 2^0, or subnormal dust: neither is reachable through
        // ToSizeString (whose numbers sit in [1, 1000)), so fall back to std formatting.
        let precision = decimals as usize;
        return format!("{number:.precision$}");
    } else {
        let denominator = 1u128 << (-exponent);
        let quotient = scaled / denominator;
        let remainder = scaled % denominator;
        if 2 * remainder >= denominator {
            quotient + 1
        } else {
            quotient
        }
    };

    if decimals == 0 {
        return quotient.to_string();
    }
    let digits = quotient.to_string();
    if (digits.len() as u32) <= decimals {
        let pad = "0".repeat(decimals as usize - digits.len());
        format!("0.{pad}{digits}")
    } else {
        let split = digits.len() - decimals as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    }
}

/// The DateTime format both footers use: `{0:yyyy-MM-dd 'at' HH:mm:ss 'UTC'}` of
/// `DateTime.UtcNow`.
fn format_utc_timestamp(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d at %H:%M:%S UTC").to_string()
}

/// `URLHelpers.HtmlEncode`: HttpUtility.HtmlEncode — which covers `&`, `<`, `>`, `"`, the
/// apostrophe as `&#39;`, the 160..=255 range as numeric entities (`&#160;` for the
/// non-breaking space, not the named `&nbsp;`) and a surrogate pair as one numeric entity for
/// its real code point — then every char still above 127 becomes a numeric entity too. Over
/// code points that is one rule: the five special characters, and `&#{code};` for anything
/// above 127.
fn html_encode(text: &str) -> String {
    let mut result = String::with_capacity(text.len() + text.len() / 8);
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\'' => result.push_str("&#39;"),
            c if (c as u32) > 127 => result.push_str(&format!("&#{};", c as u32)),
            c => result.push(c),
        }
    }
    result
}

/// .NET `XmlWriter` text escaping with its default `NewLineHandling.Replace`: `&`, `<`, `>`
/// escaped, and each line break (CRLF, CR or LF) written as one CRLF, the writer's `NewLineChars`
/// (measured on .NET 11: `a\r\nb` is written `a\r\nb`, not two breaks). Tab is written as itself.
/// The characters XML 1.0 does not allow are dropped ([`xml_allowed`]).
fn xml_escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c if !xml_allowed(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Whether XML 1.0 allows `c` (tab, line breaks and the rest of `Char` but U+FFFE and U+FFFF).
/// .NET's writer refuses a name with any other character, which ends the whole index in an error;
/// the port drops the character instead (see the module docs).
fn xml_allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || ((c as u32) >= 0x20 && c != '\u{FFFE}' && c != '\u{FFFF}')
}

/// .NET `XmlWriter` attribute escaping: `&`, `<`, `>`, `"` escaped and the three whitespace
/// characters written as numeric character references. Other control characters are dropped
/// like they are in text.
fn xml_escape_attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\t' => out.push_str("&#x9;"),
            c if !xml_allowed(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Newtonsoft.Json's default string escaping: the two structural characters, the five named
/// control escapes, everything else below 0x20 as `\u00xx`, and all other characters written
/// as themselves (UTF-8, no ASCII escaping).
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Legacy's culture `String.CompareTo` for names, as the sort comparison for files and folders: the ICU root collation,
/// which .NET uses for its culture comparisons (ICU on Linux and macOS, and on Windows since .NET 5). It compares whole
/// names case-insensitively first (`Apple` before `apricot`, `data` before `Documents`, punctuation before digits before
/// letters, so `_a` before `~x` before `1`), puts accented letters with their base letter (`café` before `cafz`, `ä`
/// right after `a`), sorts other scripts in their own order rather than after every Latin name, and decides a name that
/// is a pure case variant of another by case, the lowercase one first (#162).
fn compare_dotnet(a: &str, b: &str) -> Ordering {
    use icu_collator::{Collator, CollatorBorrowed};
    static COLLATOR: std::sync::LazyLock<CollatorBorrowed<'static>> =
        std::sync::LazyLock::new(|| Collator::try_new(Default::default(), Default::default()).expect("the root collation is compiled in"));
    COLLATOR.compare(a, b)
}

/// `Path.GetFileName`: everything after the last directory separator, or the whole string when
/// there is none; a path that ends in a separator has no file name. Unix .NET treats '\\' as a
/// regular character, Windows .NET treats both separators, and the port branches the same way
/// at run time.
fn get_file_name(path: &str) -> &str {
    if path.is_empty() {
        return path;
    }
    let windows = std::env::consts::OS == "windows";
    let mut separator = path.rfind('/');
    if windows {
        if let Some(backslash) = path.rfind('\\') {
            separator = Some(separator.map_or(backslash, |slash| slash.max(backslash)));
        }
    }
    match separator {
        None => path,
        Some(index) if index + 1 >= path.len() => "",
        Some(index) => &path[index + 1..],
    }
}

/// `Path.GetFullPath` for the HTML indexer: an absolute path with `.` and `..` resolved
/// lexically, without touching the filesystem, without resolving symlinks, and with a
/// trailing separator kept (`.NET`'s GetFullPath("/tmp/foo/") is "/tmp/foo/"). The Unix branch
/// reproduces .NET's algorithm; the Windows branch leans on `std::path::absolute`, whose
/// differences (no trailing separator, drive handling) only show on Windows.
fn get_full_path(path: &str) -> String {
    if path.is_empty() {
        // .NET throws for an empty path; the scan below fails on it the same way.
        return path.to_string();
    }
    if std::env::consts::OS == "windows" {
        return std::path::absolute(path)
            .map(|full| full.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string());
    }

    let joined = if path.starts_with('/') {
        path.to_string()
    } else {
        let cwd = std::env::current_dir()
            .map(|cwd| cwd.to_string_lossy().into_owned())
            .unwrap_or_default();
        if cwd.ends_with('/') {
            format!("{cwd}{path}")
        } else {
            format!("{cwd}/{path}")
        }
    };

    let ends_with_separator = joined.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            // .NET pops past the root silently: GetFullPath("/..") is "/".
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }

    let mut full = String::new();
    if parts.is_empty() {
        full.push('/');
    } else {
        full.push('/');
        full.push_str(&parts.join("/"));
        if ends_with_separator {
            full.push('/');
        }
    }
    full
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use chrono::NaiveDateTime;

    /// A fresh working folder for one test, under the system temp dir.
    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sharex-tools-directory-indexer-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_dir(parent: &std::path::Path, name: &str) -> PathBuf {
        let path = parent.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_file(parent: &std::path::Path, name: &str, size: usize) {
        std::fs::write(parent.join(name), vec![b'x'; size]).unwrap();
    }

    /// root/a.txt 500 B, root/b.txt 100 B, root/sub1/c.txt 100 B, root/sub2 empty. The root
    /// totals: 700 B, 3 files, 2 folders. Each test passes its own tag so parallel tests never
    /// share the folder.
    fn tree_a(tag: &str) -> PathBuf {
        let base = test_dir(&format!("tree-a-{tag}"));
        let root = make_dir(&base, "root");
        write_file(&root, "b.txt", 100);
        write_file(&root, "a.txt", 500);
        let sub1 = make_dir(&root, "sub1");
        write_file(&sub1, "c.txt", 100);
        make_dir(&root, "sub2");
        root
    }

    fn settings_with(output: IndexerOutput) -> IndexerSettings {
        IndexerSettings {
            output,
            add_footer: false,
            ..IndexerSettings::default()
        }
    }

    #[test]
    fn settings_defaults_match_legacy() {
        let settings = IndexerSettings::default();
        assert_eq!(settings.output, IndexerOutput::Html);
        assert!(settings.skip_hidden_folders);
        assert!(settings.skip_hidden_files);
        assert!(!settings.skip_files);
        assert_eq!(settings.max_depth_level, 0);
        assert!(settings.show_size_info);
        assert!(settings.add_footer);
        assert_eq!(settings.indentation_text, "|___");
        assert!(!settings.add_empty_line_after_folders);
        assert!(!settings.use_custom_css_file);
        assert!(!settings.display_path);
        assert!(!settings.display_path_limited);
        assert_eq!(settings.custom_css_file_path, "");
        assert!(settings.use_attribute);
        assert!(settings.create_parseable_json);
        assert!(!settings.binary_units);
    }

    #[test]
    fn output_choices_match_the_view_model() {
        let choices = output_choices();
        let names: Vec<&str> = choices.iter().map(|choice| choice.name).collect();
        assert_eq!(names, ["HTML", "Text", "XML", "JSON"]);
        let extensions: Vec<&str> = choices.iter().map(|choice| choice.extension).collect();
        assert_eq!(extensions, ["html", "txt", "xml", "json"]);
        let values = [
            IndexerOutput::Html,
            IndexerOutput::Txt,
            IndexerOutput::Xml,
            IndexerOutput::Json,
        ];
        assert!(choices
            .iter()
            .zip(values)
            .all(|(choice, value)| choice.value == value));
    }

    #[test]
    fn suggested_file_name_trims_and_names_the_folder() {
        assert_eq!(suggested_file_name("/tmp/root"), "Index for root");
        assert_eq!(suggested_file_name("/tmp/root/"), "Index for root");
        assert_eq!(suggested_file_name("/tmp/root//"), "Index for root");
        assert_eq!(suggested_file_name("root"), "Index for root");
        assert_eq!(suggested_file_name("/"), "Index for ");
    }

    /// NumberExtensions.ToSizeString, decimal and binary, including the values that need the
    /// exact-value half-away-from-zero rounding and the log-based place.
    #[test]
    fn size_string_matches_legacy() {
        let size = |bytes: i64| to_size_string(bytes, false, 2);
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1), "1 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(-5), "0 B");
        assert_eq!(size(1000), "1.00 KB");
        assert_eq!(size(1001), "1.00 KB");
        assert_eq!(size(1500), "1.50 KB");
        // 1125 / 1000 is exactly 1.125: .NET's "0.00" format rounds it up (Rust's {:.2} would
        // print "1.12", which is why this port has its own formatter).
        assert_eq!(size(1125), "1.13 KB");
        assert_eq!(size(999999), "1000.00 KB");
        assert_eq!(size(1_000_000), "1.00 MB");
        assert_eq!(size(1_500_000), "1.50 MB");
        assert_eq!(size(i64::MAX), "9.22 EB");

        let binary = |bytes: i64| to_size_string(bytes, true, 2);
        assert_eq!(binary(1023), "1023 B");
        assert_eq!(binary(1024), "1.00 KiB");
        assert_eq!(binary(1536), "1.50 KiB");
        assert_eq!(binary(1152), "1.13 KiB");
        assert_eq!(binary(1_048_576), "1.00 MiB");
        assert_eq!(binary(i64::MAX), "8.00 EiB");

        // The decimal places are clamped to 0..=3, and 0 gives an integer with rounding.
        assert_eq!(to_size_string(1500, false, 0), "2 KB");
        assert_eq!(to_size_string(1235, false, 3), "1.235 KB");
        assert_eq!(to_size_string(1000, false, 5), "1.000 KB");
    }

    /// The invariant culture's N0 grouping for the HTML folder summary.
    #[test]
    fn counts_group_like_n0() {
        assert_eq!(count_text(1, false), "1 file");
        assert_eq!(count_text(2, false), "2 files");
        assert_eq!(count_text(1, true), "1 folder");
        assert_eq!(count_text(2, true), "2 folders");
        assert_eq!(count_text(1234, true), "1,234 folders");
        assert_eq!(count_text(1_234_567, false), "1,234,567 files");
    }

    /// The name comparison follows .NET's culture sort: whole names case-insensitively, case
    /// only as a tie-break, and punctuation before digits.
    #[test]
    fn name_ordering_matches_legacy_for_ascii() {
        // Case is ignored across the whole name first: the case tie-break never applies here,
        // even when the first characters differ in case.
        assert_eq!(compare_dotnet("Apple", "apricot"), Ordering::Less);
        assert_eq!(compare_dotnet("apricot", "Apple"), Ordering::Greater);
        assert_eq!(compare_dotnet("data", "Documents"), Ordering::Less);
        assert_eq!(compare_dotnet("Documents", "data"), Ordering::Greater);
        // Punctuation sorts before digits ('_' and '~' included, like the root collation).
        assert_eq!(compare_dotnet("_a", "~x"), Ordering::Less);
        assert_eq!(compare_dotnet("~x", "1"), Ordering::Less);
        assert_eq!(compare_dotnet("_a", "1"), Ordering::Less);
        // A pure case variant: the lowercase name comes first.
        assert_eq!(compare_dotnet("a.txt", "A.txt"), Ordering::Less);
        assert_eq!(compare_dotnet("A.txt", "a.txt"), Ordering::Greater);
        // Digits compare by value.
        assert_eq!(compare_dotnet("a1.txt", "A2.txt"), Ordering::Less);
        assert_eq!(compare_dotnet("b10.txt", "b2.txt"), Ordering::Less);
        // A prefix sorts first.
        assert_eq!(compare_dotnet("abc", "abcd"), Ordering::Less);
        assert_eq!(compare_dotnet("abc", "abc"), Ordering::Equal);
        assert_eq!(compare_dotnet("", "a"), Ordering::Less);
        // Accents sort with their base letter and other scripts in their own order, as .NET sorts them (#162).
        let mut names = vec!["cafz", "café", "Éclair", "eclair", "ä", "b", "a", "Яблоко", "Арбуз", "日本", "zebra"];
        names.sort_by(|a, b| compare_dotnet(a, b));
        assert_eq!(names, ["a", "ä", "b", "café", "cafz", "eclair", "Éclair", "zebra", "Арбуз", "Яблоко", "日本"]);
        // The order .NET 11 printed for these names with `String.CompareTo` in en-US (29 Nov 2026).
        let mut names = vec![
            "cafz", "café", "Éclair", "eclair", "ä", "b", "a", "Яблоко", "Арбуз", "日本", "zebra", "_a", "~x", "1", "A.txt", "a.txt", "Documents", "data",
        ];
        names.sort_by(|a, b| compare_dotnet(a, b));
        assert_eq!(
            names,
            ["_a", "~x", "1", "a", "ä", "a.txt", "A.txt", "b", "café", "cafz", "data", "Documents", "eclair", "Éclair", "zebra", "Арбуз", "Яблоко", "日本"]
        );
    }

    /// Path.GetFileName's edge cases, as .NET behaves on Unix.
    #[test]
    fn file_name_edges_match_dotnet() {
        assert_eq!(get_file_name("/tmp/root"), "root");
        assert_eq!(get_file_name("/tmp/root/"), "");
        assert_eq!(get_file_name("root"), "root");
        assert_eq!(get_file_name("/"), "");
        assert_eq!(get_file_name(""), "");
    }

    /// Path.GetFullPath on Unix: absolute, "." and ".." resolved lexically, trailing separator
    /// kept, no filesystem access.
    #[test]
    fn full_path_matches_dotnet_on_unix() {
        if std::env::consts::OS == "windows" {
            // The Windows branch leans on std::path::absolute instead; these .NET shapes are
            // the Unix algorithm's.
            return;
        }
        assert_eq!(get_full_path("/tmp/foo"), "/tmp/foo");
        assert_eq!(get_full_path("/tmp/foo/"), "/tmp/foo/");
        assert_eq!(get_full_path("/tmp/./x/../y"), "/tmp/y");
        assert_eq!(get_full_path("/.."), "/");
        assert_eq!(get_full_path("/"), "/");
        assert_eq!(get_full_path(""), "");

        let cwd = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let relative = get_full_path("foo");
        assert!(relative.starts_with(&cwd));
        assert!(relative.ends_with("/foo"));
    }

    /// The scan: hidden entries skipped by default, sorted file and folder lists, sizes and
    /// totals summed bottom-up.
    #[test]
    fn scan_builds_the_folder_tree_like_legacy() {
        let base = test_dir("scan");
        let root = make_dir(&base, "root");
        // Created out of order on purpose: the sort has to put them in order.
        for name in ["C.txt", "a.txt", "B.txt"] {
            write_file(&root, name, 10);
        #[cfg(windows)]
        for path in [root.join(".hidden.txt"), hidden_dir] {
            // Windows hides by attribute, not by name.
            assert!(std::process::Command::new("attrib").arg("+h").arg(&path).status().unwrap().success());
        }
        #[cfg(windows)]
        write_file(&root, ".visible", 0);
        }
        write_file(&root, ".hidden.txt", 5);
        let hidden_dir = make_dir(&root, ".hiddendir");
        write_file(&hidden_dir, "inner.txt", 7);
        let zzz = make_dir(&root, "zzz");
        write_file(&zzz, "deep.txt", 8);

        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            ..IndexerSettings::default()
        };
        let mut folder =
            get_folder_info(&root.to_string_lossy(), &settings, 0, &mut Vec::new()).unwrap();
        folder.update();

        // Files sorted case-insensitively (a, B, C), the dot file skipped by default.
        let file_names: Vec<&str> = folder.files.iter().map(|f| f.name.as_str()).collect();
        let dot_name: &[&str] = if cfg!(windows) { &[".visible"] } else { &[] };
        assert_eq!(file_names, [dot_name, &["a.txt", "B.txt", "C.txt"]].concat());
        // The hidden folder is skipped by default; zzz sorted after the files' folder list.
        assert_eq!(folder.folders.len(), 1);
        assert_eq!(folder.folders[0].folder_name(), "zzz");

        // Sizes and totals from everything below.
        assert_eq!(folder.size, 30 + 8);
        assert_eq!(folder.total_file_count, dot_name.len() + 4);
        assert_eq!(folder.total_folder_count, 1);
        assert!(!folder.is_empty());
        assert!(!folder.folders[0].is_empty());

    /// `C:` alone is the current folder of the drive, so the root keeps its separator.
    #[test]
    fn a_drive_root_keeps_its_separator() {
        assert_eq!(trim_separators("C:\\"), "C:\\");
        assert_eq!(trim_separators("C:\\a\\"), "C:\\a");
        assert_eq!(trim_separators("C:\\a"), "C:\\a");
        assert_eq!(trim_separators("/tmp/a"), "/tmp/a");
    }

    /// `File.ReadAllText(path, Encoding.UTF8)`: a style sheet in another encoding is still used.
    #[test]
    fn a_style_sheet_that_is_not_utf8_is_used() {
        let dir = test_dir("css-encoding");
        let css = dir.join("style.css");
        fs::write(&css, b"\xEF\xBB\xBFbody{} /* caf\xE9 */").unwrap();
        let settings = IndexerSettings {
            use_custom_css_file: true,
            custom_css_file_path: css.to_string_lossy().into_owned(),
            ..IndexerSettings::default()
        };
        assert!(get_css_style(&settings).unwrap().contains("\r\nbody{} /* caf\u{FFFD} */\r\n"));
    }

        // Both hidden switches off: the dot entries come back.
        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            skip_hidden_folders: false,
            skip_hidden_files: false,
            ..IndexerSettings::default()
        };
        let mut folder =
            get_folder_info(&root.to_string_lossy(), &settings, 0, &mut Vec::new()).unwrap();
        folder.update();
        let file_names: Vec<&str> = folder.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(file_names, [&[".hidden.txt"], dot_name, &["a.txt", "B.txt", "C.txt"]].concat());
        assert_eq!(folder.folders.len(), 2);
        // Sorted by name: .hiddendir before zzz, same culture rule.
        assert_eq!(folder.folders[0].folder_name(), ".hiddendir");
        assert_eq!(folder.total_file_count, dot_name.len() + 6);
        assert_eq!(folder.total_folder_count, 2);
        assert_eq!(folder.size, 5 + 10 + 10 + 10 + 7 + 8);
    }

    /// IndexerText: the default indentation, sizes on folders only when positive and always on
    /// files, sub folders before files.
    #[test]
    fn text_output_matches_legacy() {
        let root = tree_a("text-output");
        let settings = settings_with(IndexerOutput::Txt);

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = [
            "root [700 B]",
            "|___sub1 [100 B]",
            "|___|___c.txt [100 B]",
            "|___sub2",
            "|___a.txt [500 B]",
            "|___b.txt [100 B]",
        ]
        .join("\n");
        assert_eq!(output, expected);
    }

    /// IndexerText with AddEmptyLineAfterFolders, a custom indentation text and no sizes.
    #[test]
    fn text_output_options_match_legacy() {
        let root = tree_a("text-options");

        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            add_footer: false,
            add_empty_line_after_folders: true,
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        // The empty line goes before every sub folder's row and before every file list,
        // including the one inside a sub folder.
        let expected = [
            "root [700 B]",
            "",
            "|___sub1 [100 B]",
            "",
            "|___|___c.txt [100 B]",
            "",
            "|___sub2",
            "",
            "|___a.txt [500 B]",
            "|___b.txt [100 B]",
        ]
        .join("\n");
        assert_eq!(output, expected);

        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            add_footer: false,
            indentation_text: "  ".to_string(),
            show_size_info: false,
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = [
            "root",
            "  sub1",
            "    c.txt",
            "  sub2",
            "  a.txt",
            "  b.txt",
        ]
        .join("\n");
        assert_eq!(output, expected);
    }

    /// The text footer: an underscore rule as long as the footer line, and a parseable UTC
    /// timestamp in legacy's format.
    #[test]
    fn text_footer_matches_legacy_shape() {
        let root = tree_a("text-footer");
        let settings = settings_with(IndexerOutput::Txt);
        let settings = IndexerSettings {
            add_footer: true,
            ..settings
        };

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), 8);

        let footer = lines[7];
        let timestamp = footer
            .strip_prefix("Generated by ShareX Directory Indexer on ")
            .and_then(|rest| {
                rest.strip_suffix(". Latest version can be downloaded from: https://getsharex.com")
            })
            .expect("footer shape");
        assert!(NaiveDateTime::parse_from_str(timestamp, "%Y-%m-%d at %H:%M:%S UTC").is_ok());

        // The rule is exactly as long as the footer line.
        let rule = lines[6];
        assert!(rule.chars().all(|c| c == '_'));
        assert_eq!(rule.chars().count(), footer.chars().count());
    }

    /// IndexerHtml: the whole document, with the default CSS embedded, the folder summary span,
    /// the file list and nested border divs.
    #[test]
    fn html_output_matches_legacy() {
        let root = tree_a("html-output");
        let settings = settings_with(IndexerOutput::Html);

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected: Vec<String> = [
            "<!DOCTYPE html>".to_string(),
            "<html>".to_string(),
            "<head>".to_string(),
            "<meta charset=\"UTF-8\">".to_string(),
            "<meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\">".to_string(),
            "<title>Index for root</title>".to_string(),
            format!("<style type=\"text/css\">\r\n{DEFAULT_CSS}\r\n</style>"),
            "</head>".to_string(),
            "<body>".to_string(),
            "<h1>root <span class=\"FolderInfo\">700 B (3 files, 2 folders)</span></h1>"
                .to_string(),
            "<div class=\"MainFolderBorder\">".to_string(),
            "<ul>".to_string(),
            "<li>a.txt <span class=\"FileSize\">500 B</span></li>".to_string(),
            "<li>b.txt <span class=\"FileSize\">100 B</span></li>".to_string(),
            "</ul>".to_string(),
            "<h2>sub1 <span class=\"FolderInfo\">100 B (1 file)</span></h2>".to_string(),
            "<div class=\"FolderBorder\">".to_string(),
            "<ul>".to_string(),
            "<li>c.txt <span class=\"FileSize\">100 B</span></li>".to_string(),
            "</ul>".to_string(),
            "</div>".to_string(),
            "<h2>sub2</h2>".to_string(),
            "<div class=\"FolderBorder\">".to_string(),
            "</div>".to_string(),
            "</div>".to_string(),
            "</body>".to_string(),
            "</html>".to_string(),
        ]
        .to_vec();
        assert_eq!(output, expected.join("\n"));
    }

    /// IndexerHtml's DisplayPath and DisplayPathLimited: the heading title becomes the folder
    /// path, limited to after the last backslash of the root's full path.
    #[test]
    fn html_display_path_matches_legacy() {
        let root = tree_a("display-path");
        let full_root = root.to_string_lossy().into_owned();
        // The sub folder's path the way the scan builds it: the root's full path joined with
        // the platform's separator.
        let sub1_path = std::path::Path::new(&full_root)
            .join("sub1")
            .to_string_lossy()
            .into_owned();

        let settings = IndexerSettings {
            output: IndexerOutput::Html,
            add_footer: false,
            display_path: true,
            ..IndexerSettings::default()
        };
        let output = index(&full_root, &settings).unwrap();
        assert!(output.contains(&format!(
            "<h1>{} <span class=\"FolderInfo\">700 B (3 files, 2 folders)</span></h1>",
            html_encode(&full_root)
        )));
        assert!(output.contains(&format!(
            "<h2>{} <span class=\"FolderInfo\">100 B (1 file)</span></h2>",
            html_encode(&sub1_path)
        )));

        // DisplayPathLimited trims to after the last '\\' of the root's full path, which on
        // Unix (no backslash in the temp path) leaves the path unchanged and on Windows leaves
        // the folder names. Compute it the way the indexer does, so the expectation is right
        // on both.
        let settings = IndexerSettings {
            output: IndexerOutput::Html,
            add_footer: false,
            display_path: true,
            display_path_limited: true,
            ..IndexerSettings::default()
        };
        let output = index(&full_root, &settings).unwrap();
        let pre_path_trim = full_root.rfind('\\').map_or(0, |index| index + 1);
        assert!(output.contains(&format!(
            "<h1>{} <span class=\"FolderInfo\">700 B (3 files, 2 folders)</span></h1>",
            html_encode(&full_root[pre_path_trim..])
        )));
        assert!(output.contains(&format!(
            "<h2>{} <span class=\"FolderInfo\">100 B (1 file)</span></h2>",
            html_encode(&sub1_path[pre_path_trim..])
        )));
    }

    /// The HTML footer line: the ShareX link and a parseable UTC timestamp in a div.
    #[test]
    fn html_footer_matches_legacy_shape() {
        let root = tree_a("html-footer");
        let settings = IndexerSettings {
            output: IndexerOutput::Html,
            ..IndexerSettings::default()
        };

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let footer_line = output
            .lines()
            .find(|line| line.starts_with("<div>Generated by"))
            .expect("footer div");
        let timestamp = footer_line
            .strip_prefix("<div>Generated by <a href=\"https://getsharex.com\">ShareX Directory Indexer</a> on ")
            .and_then(|rest| rest.strip_suffix("</div>"))
            .expect("footer shape");
        assert!(NaiveDateTime::parse_from_str(timestamp, "%Y-%m-%d at %H:%M:%S UTC").is_ok());
        // It sits between the root's border div and </body>.
        let body_end = output.find("</body>").unwrap();
        let footer_start = output.find(footer_line).unwrap();
        assert!(footer_start < body_end);
    }

    /// IndexerHtml with a custom CSS file, and the fallbacks legacy checks: the setting off, an
    /// empty path and a missing file all give the default style.
    #[test]
    fn html_custom_css_matches_legacy() {
        let root = tree_a("custom-css");
        let base = std::path::Path::new(&root).parent().unwrap();
        let css_path = base.join("custom.css");
        std::fs::write(&css_path, "body { color: red; }").unwrap();

        let settings = IndexerSettings {
            output: IndexerOutput::Html,
            add_footer: false,
            use_custom_css_file: true,
            custom_css_file_path: css_path.to_string_lossy().into_owned(),
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert!(output.contains("<style type=\"text/css\">\r\nbody { color: red; }\r\n</style>"));

        for (use_custom, path) in [
            (false, css_path.to_string_lossy().into_owned()),
            (true, String::new()),
            (
                true,
                base.join("no-such.css").to_string_lossy().into_owned(),
            ),
        ] {
            let settings = IndexerSettings {
                output: IndexerOutput::Html,
                add_footer: false,
                use_custom_css_file: use_custom,
                custom_css_file_path: path,
                ..IndexerSettings::default()
            };
            let output = index(&root.to_string_lossy(), &settings).unwrap();
            assert!(output.contains(&format!(
                "<style type=\"text/css\">\r\n{DEFAULT_CSS}\r\n</style>"
            )));
        }
    }

    /// IndexerXml with UseAttribute: attributes, self-closing empty folders, two-space
    /// indentation and CRLF newlines, exactly as .NET's XmlWriter writes them.
    #[test]
    fn xml_output_with_attributes_matches_legacy() {
        let root = tree_a("xml-attributes");
        let settings = settings_with(IndexerOutput::Xml);

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected: Vec<String> = [
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>".to_string(),
            "<Folder Name=\"root\" Size=\"700 B\">".to_string(),
            "  <Files>".to_string(),
            "    <File Name=\"a.txt\" Size=\"500 B\" />".to_string(),
            "    <File Name=\"b.txt\" Size=\"100 B\" />".to_string(),
            "  </Files>".to_string(),
            "  <Folders>".to_string(),
            "    <Folder Name=\"sub1\" Size=\"100 B\">".to_string(),
            "      <Files>".to_string(),
            "        <File Name=\"c.txt\" Size=\"100 B\" />".to_string(),
            "      </Files>".to_string(),
            "    </Folder>".to_string(),
            "    <Folder Name=\"sub2\" />".to_string(),
            "  </Folders>".to_string(),
            "</Folder>".to_string(),
        ]
        .to_vec();
        assert_eq!(output, expected.join("\r\n"));
    }

    /// IndexerXml with UseAttribute=false: name and size as child elements.
    #[test]
    fn xml_output_with_elements_matches_legacy() {
        let root = tree_a("xml-elements");
        let settings = IndexerSettings {
            output: IndexerOutput::Xml,
            add_footer: false,
            use_attribute: false,
            ..IndexerSettings::default()
        };

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected: Vec<String> = [
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>".to_string(),
            "<Folder>".to_string(),
            "  <Name>root</Name>".to_string(),
            "  <Size>700 B</Size>".to_string(),
            "  <Files>".to_string(),
            "    <File>".to_string(),
            "      <Name>a.txt</Name>".to_string(),
            "      <Size>500 B</Size>".to_string(),
            "    </File>".to_string(),
            "    <File>".to_string(),
            "      <Name>b.txt</Name>".to_string(),
            "      <Size>100 B</Size>".to_string(),
            "    </File>".to_string(),
            "  </Files>".to_string(),
            "  <Folders>".to_string(),
            "    <Folder>".to_string(),
            "      <Name>sub1</Name>".to_string(),
            "      <Size>100 B</Size>".to_string(),
            "      <Files>".to_string(),
            "        <File>".to_string(),
            "          <Name>c.txt</Name>".to_string(),
            "          <Size>100 B</Size>".to_string(),
            "        </File>".to_string(),
            "      </Files>".to_string(),
            "    </Folder>".to_string(),
            "    <Folder>".to_string(),
            "      <Name>sub2</Name>".to_string(),
            "    </Folder>".to_string(),
            "  </Folders>".to_string(),
            "</Folder>".to_string(),
        ]
        .to_vec();
        assert_eq!(output, expected.join("\r\n"));
    }

    /// IndexerJson's parseable output, byte for byte, and valid JSON (it round-trips through
    /// serde_json). Note the empty folder's "Size": "0 B", which legacy writes too.
    #[test]
    fn json_parseable_output_matches_legacy() {
        let root = tree_a("json-parseable");
        let settings = settings_with(IndexerOutput::Json);

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = r#"{
  "Name": "root",
  "Size": "700 B",
  "Folders": [
    {
      "Name": "sub1",
      "Size": "100 B",
      "Files": [
        {
          "Name": "c.txt",
          "Size": "100 B"
        }
      ]
    },
    {
      "Name": "sub2",
      "Size": "0 B"
    }
  ],
  "Files": [
    {
      "Name": "a.txt",
      "Size": "500 B"
    },
    {
      "Name": "b.txt",
      "Size": "100 B"
    }
  ]
}"#;
        assert_eq!(output, expected);

        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed["Name"], "root");
        assert_eq!(parsed["Size"], "700 B");
        assert_eq!(parsed["Folders"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["Files"].as_array().unwrap().len(), 2);
    }

    /// IndexerJson's simple output: one property per folder holding an array of the sub folder
    /// objects then the file names, with the empty folder as an empty array.
    #[test]
    fn json_simple_output_matches_legacy() {
        let root = tree_a("json-simple");
        let settings = IndexerSettings {
            output: IndexerOutput::Json,
            add_footer: false,
            create_parseable_json: false,
            ..IndexerSettings::default()
        };

        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = r#"{
  "root": [
    {
      "sub1": [
        "c.txt"
      ]
    },
    {
      "sub2": []
    },
    "a.txt",
    "b.txt"
  ]
}"#;
        assert_eq!(output, expected);

        // Two folders with the same name at different levels write two properties with that
        // name, like Newtonsoft's writer does (a map would collapse them).
        let base = test_dir("json-dup");
        let dup_root = make_dir(&base, "dup");
        make_dir(&dup_root, "same");
        let other = make_dir(&dup_root, "other");
        let same_again = make_dir(&other, "same");
        write_file(&same_again, "f.txt", 1);
        let output = index(&dup_root.to_string_lossy(), &settings).unwrap();
        assert_eq!(output.matches("\"same\": [").count(), 2);
    }

    /// The four formats over a folder with names that need escaping, and the text output that
    /// needs none. The file names are legal on every platform (Windows forbids < > " in names,
    /// which is why the raw escapers are unit-tested separately).
    #[test]
    fn names_are_escaped_like_legacy() {
        let base = test_dir("escape");
        let root = make_dir(&base, "esc");
        write_file(&root, "a&b.txt", 10);
        let sub = make_dir(&root, "d&e");
        write_file(&sub, "it's.txt", 5);
        write_file(&root, "é.txt", 1);

        // HTML encodes the ampersands, the apostrophe and the non-ASCII name.
        let settings = settings_with(IndexerOutput::Html);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert!(output.contains("<li>a&amp;b.txt <span class=\"FileSize\">10 B</span></li>"));
        assert!(output.contains("<h2>d&amp;e <span class=\"FolderInfo\">5 B (1 file)</span></h2>"));
        assert!(output.contains("<li>it&#39;s.txt <span class=\"FileSize\">5 B</span></li>"));
        assert!(output.contains("<li>&#233;.txt <span class=\"FileSize\">1 B</span></li>"));

        // XML escapes the ampersand in attributes and text, and keeps é as UTF-8.
        let settings = settings_with(IndexerOutput::Xml);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert!(output.contains("<File Name=\"a&amp;b.txt\" Size=\"10 B\" />"));
        assert!(output.contains("<Folder Name=\"d&amp;e\" Size=\"5 B\">"));
        assert!(output.contains("<File Name=\"it's.txt\" Size=\"5 B\" />"));
        assert!(output.contains("<File Name=\"é.txt\" Size=\"1 B\" />"));

        // JSON escapes nothing but the structural characters; é stays as itself.
        let settings = settings_with(IndexerOutput::Json);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert!(output.contains("\"Name\": \"a&b.txt\""));
        assert!(output.contains("\"Name\": \"it's.txt\""));
        assert!(output.contains("\"Name\": \"é.txt\""));

        // Text writes the names as they are.
        let settings = settings_with(IndexerOutput::Txt);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert!(output.contains("|___a&b.txt [10 B]"));
        assert!(output.contains("|___é.txt [1 B]"));

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The escapers over the characters that cannot appear in a file name on every platform.
    #[test]
    fn escapers_match_legacy() {
        assert_eq!(html_encode("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
        assert_eq!(html_encode("a'b"), "a&#39;b");
        assert_eq!(html_encode("é"), "&#233;");
        // The non-breaking space is a numeric entity, not the named &nbsp;.
        assert_eq!(html_encode("x\u{a0}y"), "x&#160;y");
        // A character outside the BMP is one entity with the real code point, never two
        // surrogate halves.
        assert_eq!(html_encode("\u{1F600}"), "&#128512;");

        assert_eq!(xml_escape_attribute("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
        assert_eq!(xml_escape_attribute("a\nb"), "a&#xA;b");
        assert_eq!(xml_escape_text("a<b>&c"), "a&lt;b&gt;&amp;c");
        // What .NET 11's `XmlWriter` wrote for these names (29 Nov 2026): every line break in text is one CRLF, and
        // attributes keep them as character references.
        assert_eq!(xml_escape_text("a\nb"), "a\r\nb");
        assert_eq!(xml_escape_text("a\rb"), "a\r\nb");
        assert_eq!(xml_escape_text("a\r\nb"), "a\r\nb");
        assert_eq!(xml_escape_attribute("a\r\nb"), "a&#xD;&#xA;b");
        // .NET refuses these; the port drops them.
        assert_eq!(xml_escape_text("a\u{FFFE}b\u{FFFF}c"), "abc");
        assert_eq!(xml_escape_attribute("a\u{FFFE}b"), "ab");
        // XML 1.0 does not allow other control characters, even as references: dropped.
        assert_eq!(xml_escape_attribute("a\u{1}b"), "ab");
        assert_eq!(xml_escape_text("a\u{1}b"), "ab");

        assert_eq!(json_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(json_string("a\nb"), "\"a\\nb\"");
        assert_eq!(json_string("a\u{1}b"), "\"a\\u0001b\"");
    }

    /// With UseAttribute false an empty folder name (a path ending in a separator) is a
    /// self-closed `<Name />`, the way XmlWriter renders an element with no content; with
    /// attributes it is an empty `Name=""`.
    #[test]
    fn xml_empty_name_self_closes_like_xml_writer() {
        let base = test_dir("xml-empty-name");
        let root = make_dir(&base, "emp");
        let with_separator = format!("{}{}", root.to_string_lossy(), std::path::MAIN_SEPARATOR);

        let settings = IndexerSettings {
            output: IndexerOutput::Xml,
            add_footer: false,
            use_attribute: false,
            ..IndexerSettings::default()
        };
        let output = index(&with_separator, &settings).unwrap();
        assert_eq!(
            output,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<Folder>\r\n  <Name />\r\n</Folder>"
        );

        let settings = settings_with(IndexerOutput::Xml);
        let output = index(&with_separator, &settings).unwrap();
        assert_eq!(
            output,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<Folder Name=\"\" />"
        );
    }

    /// A symlinked folder pointing back at a folder being scanned is listed but not descended
    /// into, where legacy would recurse until the stack overflows. A symlink to any other
    /// folder is still followed, like legacy.
    #[test]
    fn symlink_loop_is_listed_but_not_descended() {
        if std::env::consts::OS == "windows" {
            // The fixture is built with ln, Unix tooling; the guard itself runs the same code
            // on every platform.
            return;
        }
        let base = test_dir("symlink-loop");
        let root = make_dir(&base, "looproot");
        write_file(&root, "a.txt", 5);
        let real = make_dir(&root, "real");
        write_file(&real, "inner.txt", 3);

        let status = std::process::Command::new("ln")
            .arg("-s")
            // The folder itself: points at an ancestor being scanned.
            .arg(&root)
            .arg(root.join("loop"))
            .status()
            .unwrap();
        assert!(status.success());
        let status = std::process::Command::new("ln")
            .arg("-s")
            // A sibling folder: not an ancestor, so still followed.
            .arg(&real)
            .arg(root.join("also"))
            .status()
            .unwrap();
        assert!(status.success());

        let settings = settings_with(IndexerOutput::Txt);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = [
            "looproot [11 B]",
            "|___also [3 B]",
            "|___|___inner.txt [3 B]",
            "|___loop",
            "|___real [3 B]",
            "|___|___inner.txt [3 B]",
            "|___a.txt [5 B]",
        ]
        .join("\n");
        assert_eq!(output, expected);
    }

    /// A scan failure that is not a missing folder is not reported as one: a folder path that
    /// is actually a file fails with the scan message, while a missing folder keeps .NET's
    /// DirectoryNotFoundException wording.
    #[test]
    fn read_errors_are_reported_by_kind() {
        let base = test_dir("read-errors");
        let file_path = base.join("not-a-folder.txt");
        std::fs::write(&file_path, b"x").unwrap();
        let settings = settings_with(IndexerOutput::Txt);

        let error = index(&file_path.to_string_lossy(), &settings).unwrap_err();
        assert!(!error
            .to_string()
            .contains("Could not find a part of the path"));
        assert!(error.to_string().contains("Could not scan the folder"));

        let missing = base.join("no-such-folder");
        let error = index(&missing.to_string_lossy(), &settings).unwrap_err();
        assert!(error.to_string().contains(&format!(
            "Could not find a part of the path '{}'",
            missing.to_string_lossy()
        )));
    }

    /// MaxDepthLevel: 0 unlimited, 1 reads only the root's contents, deeper folders still
    /// appear as empty nodes.
    #[test]
    fn depth_limit_matches_legacy() {
        let base = test_dir("depth");
        let root = make_dir(&base, "dep");
        let a = make_dir(&root, "a");
        let b = make_dir(&a, "b");
        write_file(&b, "deep.txt", 7);
        write_file(&root, "top.txt", 1);

        let settings = |max: i32| IndexerSettings {
            output: IndexerOutput::Txt,
            add_footer: false,
            max_depth_level: max,
            ..IndexerSettings::default()
        };

        let output = index(&root.to_string_lossy(), &settings(1)).unwrap();
        let expected = ["dep [1 B]", "|___a", "|___top.txt [1 B]"].join("\n");
        assert_eq!(output, expected);

        let output = index(&root.to_string_lossy(), &settings(2)).unwrap();
        let expected = ["dep [1 B]", "|___a", "|___|___b", "|___top.txt [1 B]"].join("\n");
        assert_eq!(output, expected);

        let full = [
            "dep [8 B]",
            "|___a [7 B]",
            "|___|___b [7 B]",
            "|___|___|___deep.txt [7 B]",
            "|___top.txt [1 B]",
        ]
        .join("\n");
        assert_eq!(index(&root.to_string_lossy(), &settings(3)).unwrap(), full);
        assert_eq!(index(&root.to_string_lossy(), &settings(0)).unwrap(), full);
    }

    /// SkipFiles: folders only, sizes all zero, so no size brackets at all.
    #[test]
    fn skip_files_matches_legacy() {
        let base = test_dir("skip-files");
        let root = make_dir(&base, "dep");
        let a = make_dir(&root, "a");
        make_dir(&a, "b");
        write_file(&a, "file.txt", 7);
        write_file(&root, "top.txt", 1);

        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            add_footer: false,
            skip_files: true,
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert_eq!(output, ["dep", "|___a", "|___|___b"].join("\n"));
    }

    /// BinaryUnits: every size flips to KiB-style units, 1500 B being 1.46 KiB.
    #[test]
    fn binary_units_match_legacy() {
        let base = test_dir("binary");
        let root = make_dir(&base, "bin");
        write_file(&root, "big.bin", 1500);
        write_file(&root, "small.bin", 500);

        let settings = IndexerSettings {
            output: IndexerOutput::Txt,
            add_footer: false,
            binary_units: true,
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        let expected = [
            "bin [1.95 KiB]",
            "|___big.bin [1.46 KiB]",
            "|___small.bin [500 B]",
        ]
        .join("\n");
        assert_eq!(output, expected);
    }

    /// An empty folder: every format renders it, JSON writing the "0 B" size that legacy
    /// writes there and nothing showing sizes elsewhere.
    #[test]
    fn empty_folder_matches_legacy() {
        let base = test_dir("empty");
        let root = make_dir(&base, "emp");

        let output = index(&root.to_string_lossy(), &settings_with(IndexerOutput::Txt)).unwrap();
        assert_eq!(output, "emp");

        let output = index(&root.to_string_lossy(), &settings_with(IndexerOutput::Html)).unwrap();
        let expected: Vec<String> = [
            "<!DOCTYPE html>".to_string(),
            "<html>".to_string(),
            "<head>".to_string(),
            "<meta charset=\"UTF-8\">".to_string(),
            "<meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\">".to_string(),
            "<title>Index for emp</title>".to_string(),
            format!("<style type=\"text/css\">\r\n{DEFAULT_CSS}\r\n</style>"),
            "</head>".to_string(),
            "<body>".to_string(),
            "<h1>emp</h1>".to_string(),
            "<div class=\"MainFolderBorder\">".to_string(),
            "</div>".to_string(),
            "</body>".to_string(),
            "</html>".to_string(),
        ]
        .to_vec();
        assert_eq!(output, expected.join("\n"));

        let output = index(&root.to_string_lossy(), &settings_with(IndexerOutput::Xml)).unwrap();
        assert_eq!(
            output,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<Folder Name=\"emp\" />"
        );

        let output = index(&root.to_string_lossy(), &settings_with(IndexerOutput::Json)).unwrap();
        assert_eq!(output, "{\n  \"Name\": \"emp\",\n  \"Size\": \"0 B\"\n}");

        let settings = IndexerSettings {
            output: IndexerOutput::Json,
            add_footer: false,
            create_parseable_json: false,
            ..IndexerSettings::default()
        };
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        assert_eq!(output, "{\n  \"emp\": []\n}");
    }

    /// A folder that does not exist is an error, and so is an empty path, like legacy's
    /// exceptions escaping Index.
    #[test]
    fn missing_folder_is_an_error() {
        let base = test_dir("missing");
        let missing = base.join("no-such-folder");

        for output in [
            IndexerOutput::Txt,
            IndexerOutput::Html,
            IndexerOutput::Xml,
            IndexerOutput::Json,
        ] {
            let settings = settings_with(output);
            assert!(
                index(&missing.to_string_lossy(), &settings).is_err(),
                "{output:?} should fail on a missing folder"
            );
        }
        assert!(index("", &settings_with(IndexerOutput::Txt)).is_err());
    }

    /// A folder the process may not read is an empty node in the tree, not an error, like
    /// legacy's catch (UnauthorizedAccessException).
    #[test]
    fn unreadable_folder_is_empty_not_an_error() {
        if std::env::consts::OS == "windows" {
            // The chmod path below is Unix tooling; the branch it exercises (read_dir's
            // permission error) is the Unix behavior.
            return;
        }
        let base = test_dir("locked");
        let root = make_dir(&base, "root");
        write_file(&root, "open.txt", 3);
        let locked = make_dir(&root, "locked");
        write_file(&locked, "secret.txt", 9);

        let status = std::process::Command::new("chmod")
            .arg("000")
            .arg(&locked)
            .status()
            .unwrap();
        assert!(status.success());

        let settings = settings_with(IndexerOutput::Txt);
        let output = index(&root.to_string_lossy(), &settings).unwrap();
        // Give the cleanup its permissions back before any assertion below can leave the
        // folder locked.
        let _ = std::process::Command::new("chmod")
            .arg("700")
            .arg(&locked)
            .status();

        assert_eq!(
            output,
            ["root [3 B]", "|___locked", "|___open.txt [3 B]"].join("\n")
        );
    }

    /// A tree deeper than the headings: the heading rank caps at h6, every folder shows its
    /// own summary span, and the border class switches after the root.
    #[test]
    fn deep_tree_headings_match_legacy() {
        let base = test_dir("headings");
        let mut path = make_dir(&base, "h1root");
        for depth in 2..=7 {
            path = make_dir(&path, &format!("level{depth}"));
        }
        write_file(&path, "file.txt", 10);

        let settings = settings_with(IndexerOutput::Html);
        let output = index(&base.join("h1root").to_string_lossy(), &settings).unwrap();
        let heading = |tag: &str, name: &str, span: &str| {
            format!("<{tag}>{name} <span class=\"FolderInfo\">{span}</span></{tag}>")
        };
        assert!(output.contains(&heading("h1", "h1root", "10 B (1 file, 6 folders)")));
        assert!(output.contains(&heading("h2", "level2", "10 B (1 file, 5 folders)")));
        assert!(output.contains(&heading("h3", "level3", "10 B (1 file, 4 folders)")));
        assert!(output.contains(&heading("h4", "level4", "10 B (1 file, 3 folders)")));
        assert!(output.contains(&heading("h5", "level5", "10 B (1 file, 2 folders)")));
        assert!(output.contains(&heading("h6", "level6", "10 B (1 file, 1 folder)")));
        // The seventh level stays h6, legacy's Clamp(1, 6).
        assert!(output.contains(&heading("h6", "level7", "10 B (1 file)")));
        assert_eq!(
            output.matches("<div class=\"MainFolderBorder\">").count(),
            1
        );
        assert_eq!(output.matches("<div class=\"FolderBorder\">").count(), 6);
    }
}
