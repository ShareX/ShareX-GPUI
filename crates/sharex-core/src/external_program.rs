//! Actions (`ShareX.HelpersLib.ExternalProgram`, `CodeMenuEntryActions`): an external program run on a task's file,
//! with `$input` and `$output` in its arguments, which may leave a new file for the task to carry on with.

use crate::files::file_stem;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// One action (`ExternalProgram`), as ShareX writes it in the task settings' `ExternalPrograms`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ExternalProgram {
    #[serde(deserialize_with = "lenient_bool")]
    pub is_active: bool,
    #[serde(deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub path: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub args: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub output_extension: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub extensions: String,
    #[serde(deserialize_with = "lenient_bool")]
    pub hidden_window: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub delete_input_file: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// A string, with null or a value of another type read as empty (Json.NET would fail the whole file; the action is
/// kept instead). Watch folders read their strings the same way.
pub(crate) fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        _ => String::new(),
    })
}

/// A bool, also from `"true"` / `"false"`; anything else is false.
fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::String(s) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    })
}

/// `CodeMenuEntryActions.input` and `output`, with their `$` prefix.
pub const INPUT: &str = "$input";
pub const OUTPUT: &str = "$output";

impl Default for ExternalProgram {
    /// `new ExternalProgram()`: the arguments are the quoted input path.
    fn default() -> Self {
        Self {
            is_active: false,
            name: String::new(),
            path: String::new(),
            args: format!("\"{INPUT}\""),
            output_extension: String::new(),
            extensions: String::new(),
            hidden_window: false,
            delete_input_file: false,
            other: Map::new(),
        }
    }
}

/// What a run left: the file the task carries on with, and the input file to delete once the task has taken it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult {
    pub path: PathBuf,
    pub delete_input: Option<PathBuf>,
}

impl ExternalProgram {
    /// `ExternalProgram(name, path)`.
    pub fn new(name: &str, path: &str) -> Self {
        Self { name: name.into(), path: path.into(), ..Default::default() }
    }

    /// `GetFullPath`: the path with its folder and environment variables expanded.
    pub fn full_path(&self) -> String {
        crate::paths::expand_folder_variables(&self.path)
    }

    /// `CheckExtension(path)`.
    pub fn check_extension(&self, path: &str) -> bool {
        check_extension(path, &self.extensions)
    }

    /// The file the program is asked to write: the input with `OutputExtension` (a dot added when it has none), or
    /// the input itself.
    pub fn output_path(&self, input: &str) -> String {
        if self.output_extension.trim().is_empty() {
            return input.to_string();
        }
        let p = Path::new(input);
        let stem = file_stem(p);
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut out = dir.join(stem).to_string_lossy().into_owned();
        if !self.output_extension.starts_with('.') {
            out.push('.');
        }
        out.push_str(&self.output_extension);
        out
    }

    /// The command line's arguments for `input`: the quoted input when there are no arguments, else `Args` with
    /// `$input` and `$output` in it.
    pub fn arguments(&self, input: &str) -> String {
        if self.args.is_empty() { format!("\"{input}\"") } else { parse_args(&self.args, input, &self.output_path(input)) }
    }

    /// `Run(inputPath)`: runs the program on the file and waits for it. The output file when it exists, else the
    /// input; `None` when the program or the input is missing, the extension doesn't match, or it couldn't start.
    pub fn run(&self, input: &str) -> Option<RunResult> {
        let program = self.full_path();
        let found = Path::new(&program).is_file() || crate::sys::is_app_bundle(Path::new(&program));
        if program.is_empty() || !found || input.trim().is_empty() {
            return None;
        }
        let input = input.trim_matches('"');
        if !self.check_extension(input) {
            return None;
        }
        let output = if self.args.is_empty() { input.to_string() } else { self.output_path(input) };
        let arguments = self.arguments(input);
        log::info!("Action input: \"{input}\"");
        log::info!("Action run: \"{program}\" {arguments}");
        if let Err(e) = crate::sys::run_program(Path::new(&program), &arguments, self.hidden_window) {
            log::warn!("action \"{}\" failed to run: {e}", self.name);
            return None;
        }
        if !output.is_empty() && Path::new(&output).is_file() {
            log::info!("Action output: \"{output}\"");
            let delete_input = (self.delete_input_file && !input.eq_ignore_ascii_case(&output)).then(|| PathBuf::from(input));
            return Some(RunResult { path: PathBuf::from(output), delete_input });
        }
        Some(RunResult { path: PathBuf::from(input), delete_input: None })
    }
}

/// `ExternalProgram.CheckExtension`: no extensions take every path; otherwise the path ends (ignoring case) with one
/// of them, which are split at any character that is not a letter or digit.
pub fn check_extension(path: &str, extensions: &str) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    if extensions.trim().is_empty() {
        return true;
    }
    let path = path.to_lowercase();
    extensions.split(|c: char| !c.is_alphanumeric()).filter(|e| !e.is_empty()).any(|e| path.ends_with(&format!(".{}", e.to_lowercase())))
}

/// `CodeMenuEntryActions.Parse`: `%input` becomes the quoted input path and `$input` the path as it is, then the same
/// for `%output` and `$output`.
pub fn parse_args(pattern: &str, input: &str, output: &str) -> String {
    pattern
        .replace("%input", &format!("\"{input}\""))
        .replace(INPUT, input)
        .replace("%output", &format!("\"{output}\""))
        .replace(OUTPUT, output)
}

/// How .NET splits `ProcessStartInfo.Arguments` into arguments where it has to (not on Windows, which passes the
/// string as it is): spaces and tabs separate them, double quotes group, a quote doubled inside quotes is a quote, and
/// backslashes escape a following quote (2n backslashes and a quote are n backslashes and a delimiter).
pub fn split_arguments(arguments: &str) -> Vec<String> {
    let chars: Vec<char> = arguments.chars().collect();
    let mut args = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && matches!(chars[i], ' ' | '\t') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut current = String::new();
        let mut in_quotes = false;
        while i < chars.len() && (in_quotes || !matches!(chars[i], ' ' | '\t')) {
            match chars[i] {
                '\\' => {
                    let mut slashes = 0;
                    while i < chars.len() && chars[i] == '\\' {
                        slashes += 1;
                        i += 1;
                    }
                    if i < chars.len() && chars[i] == '"' {
                        current.extend(std::iter::repeat_n('\\', slashes / 2));
                        if slashes % 2 == 1 {
                            current.push('"');
                            i += 1;
                        }
                    } else {
                        current.extend(std::iter::repeat_n('\\', slashes));
                    }
                }
                '"' => {
                    if in_quotes && i + 1 < chars.len() && chars[i + 1] == '"' {
                        current.push('"');
                        i += 2;
                    } else {
                        in_quotes = !in_quotes;
                        i += 1;
                    }
                }
                c => {
                    current.push(c);
                    i += 1;
                }
            }
        }
        args.push(current);
    }
    args
}

/// What macOS's `open` is given to run an action's application `app` and wait until it is quit, as an action waits for its
/// program: a new instance, or a running one would have to be quit, with the arguments that are files as the files it
/// opens and the rest as its arguments.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn open_app_arguments(app: &Path, arguments: &[String], is_file: impl Fn(&str) -> bool) -> Vec<OsString> {
    let (files, others): (Vec<&String>, Vec<&String>) = arguments.iter().partition(|a| is_file(a));
    let mut out: Vec<OsString> = vec!["-n".into(), "-W".into(), "-a".into(), app.into()];
    out.extend(files.into_iter().map(OsString::from));
    if !others.is_empty() {
        out.push("--args".into());
        out.extend(others.into_iter().map(OsString::from));
    }
    out
}

/// `DoFileJobs`' Perform actions: runs each action on the task's file in turn, each on the file the one before left.
/// `Ok(None)` when none ran, `Ok(Some(path))` with the file the task carries on with (the same path when the actions
/// edited it in place), or `Err(path)` with a result file that doesn't exist, which stops the task.
pub fn run_all(actions: &[ExternalProgram], input: &Path) -> Result<Option<PathBuf>, PathBuf> {
    let mut current = input.to_path_buf();
    let mut modified = false;
    for action in actions {
        let result = action.run(&current.to_string_lossy());
        let result_path = result.as_ref().map_or_else(|| current.clone(), |r| r.path.clone());
        if !result_path.is_file() {
            log::warn!("Action result file does not exist: \"{}\"", result_path.display());
            return Err(result_path);
        }
        if let Some(result) = result {
            modified = true;
            current = result.path;
            if let Some(old) = result.delete_input {
                delete_pending_input(&old);
            }
        }
    }
    Ok(modified.then_some(current))
}

/// `TaskHelpers.AddDefaultExternalPrograms`: the image programs ShareX offers when the system has them, each added
/// once by name. `search` finds a program's path (`RegistryHelpers.SearchProgramPath`).
pub fn add_default_programs(programs: &mut Vec<ExternalProgram>, search: impl Fn(&str) -> Option<String>) {
    const DEFAULTS: [(&str, &str); 5] =
        [("Paint", "mspaint.exe"), ("Paint.NET", "PaintDotNet.exe"), ("Adobe Photoshop", "Photoshop.exe"), ("IrfanView", "i_view32.exe"), ("XnView", "xnview.exe")];
    for (name, file) in DEFAULTS {
        if programs.iter().any(|p| p.name == name) {
            continue;
        }
        if let Some(path) = search(file).filter(|p| !p.is_empty()) {
            programs.push(ExternalProgram::new(name, &path));
        }
    }
}

/// `StringExtensions.ParseQuoteString`: the text between the first two quotes, or the trimmed text without quotes.
pub fn parse_quote_string(text: &str) -> String {
    let text = text.trim();
    match text.find('"') {
        Some(first) => {
            let rest = &text[first + 1..];
            rest.find('"').map_or(rest, |second| &rest[..second]).to_string()
        }
        None => text.to_string(),
    }
}

/// `DeletePendingInputFile`: removes an input file a run left to delete.
pub fn delete_pending_input(path: &Path) {
    if path.is_file() {
        log::info!("Deleting input file: \"{}\"", path.display());
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("deleting the action's input file failed: {e}");
        }
    }
}

/// The actions in `ExternalPrograms` that read: each item an action, anything that isn't one left out.
pub fn from_json(value: &Value) -> Vec<ExternalProgram> {
    value.as_array().map(|items| items.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_take_the_input_and_output_paths() {
        let mut a = ExternalProgram::new("Optimize", "tool.exe");
        assert_eq!(a.args, "\"$input\"");
        assert_eq!(a.arguments(r"C:\shots\a.png"), r#""C:\shots\a.png""#);
        a.args = "-i %input -o $output.tmp".into();
        a.output_extension = "webp".into();
        let out = a.output_path(r"C:\shots\a.png");
        assert!(out.ends_with("a.webp"));
        assert_eq!(a.arguments(r"C:\shots\a.png"), format!("-i \"C:\\shots\\a.png\" -o {out}.tmp"));
        a.args.clear();
        assert_eq!(a.arguments("x.png"), "\"x.png\"");
        // No output extension: the output is the input.
        a.output_extension = ".".into();
        assert!(a.output_path("dir/x.png").ends_with("x."));
        a.output_extension.clear();
        assert_eq!(a.output_path("dir/x.png"), "dir/x.png");
    }

    #[test]
    fn a_mac_application_opens_the_files_and_gets_the_other_arguments() {
        let open = |arguments: &[&str]| {
            let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
            open_app_arguments(Path::new("/Applications/Preview.app"), &arguments, |a| a.starts_with("/shots/"))
        };
        assert_eq!(open(&["/shots/a b.png"]), ["-n", "-W", "-a", "/Applications/Preview.app", "/shots/a b.png"]);
        assert_eq!(open(&["--fast", "/shots/a.png"]), ["-n", "-W", "-a", "/Applications/Preview.app", "/shots/a.png", "--args", "--fast"]);
        assert_eq!(open(&[]), ["-n", "-W", "-a", "/Applications/Preview.app"]);
    }

    #[test]
    fn extensions_are_split_at_anything_but_letters_and_digits() {
        assert!(check_extension("a.PNG", ""));
        assert!(check_extension("a.png", "png jpg"));
        assert!(check_extension("a.JPG", "*.png; *.jpg"));
        assert!(!check_extension("a.gif", "png,jpg"));
        assert!(!check_extension("", "png"));
        assert!(!check_extension("apng", "png"));
    }

    #[test]
    fn arguments_split_like_dotnet() {
        assert_eq!(split_arguments(r#"-i "C:\a b\x.png" -q 90"#), vec!["-i", r"C:\a b\x.png", "-q", "90"]);
        assert_eq!(split_arguments(r#"a\\"b c" d"#), vec![r"a\b c", "d"]);
        assert_eq!(split_arguments(r#"say \"hi\""#), vec!["say", "\"hi\""]);
        assert_eq!(split_arguments(r#""a""b""#), vec!["a\"b"]);
        assert!(split_arguments("   ").is_empty());
        assert_eq!(split_arguments("a\u{a0}b\nc d"), vec!["a\u{a0}b\nc", "d"]);
    }

    #[test]
    fn actions_read_and_write_as_sharex_does() {
        let json = serde_json::json!([
            { "IsActive": true, "Name": "Paint", "Path": "%windir%\\system32\\mspaint.exe", "Args": "\"$input\"",
              "OutputExtension": null, "Extensions": null, "HiddenWindow": false, "DeleteInputFile": false },
            42,
            { "IsActive": "true", "Name": "Typed oddly", "HiddenWindow": null, "Extensions": 5 }
        ]);
        let actions = from_json(&json);
        assert_eq!(actions.len(), 2);
        assert!(actions[1].is_active && !actions[1].hidden_window && actions[1].extensions.is_empty());
        assert_eq!(actions[0].name, "Paint");
        assert!(actions[0].is_active && actions[0].output_extension.is_empty());
        let written = serde_json::to_value(&actions[0]).unwrap();
        assert_eq!(written["Args"], "\"$input\"");
        assert_eq!(written["OutputExtension"], "");
    }

    #[test]
    fn actions_that_do_not_run_leave_the_file_as_it_was() {
        let dir = crate::test_support::temp_dir("actions");
        let file = dir.join("a.png");
        std::fs::write(&file, b"x").unwrap();
        let missing = ExternalProgram::new("Missing", "Z:\\no\\such.exe");
        assert_eq!(run_all(&[missing], &file), Ok(None));
        assert_eq!(run_all(&[], &dir.join("gone.png")), Ok(None));
    }

    #[test]
    fn default_programs_are_added_once_when_found() {
        let mut list = vec![ExternalProgram::new("Paint", "custom.exe")];
        add_default_programs(&mut list, |file| (file != "xnview.exe").then(|| format!("C:\\Apps\\{file}")));
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Paint", "Paint.NET", "Adobe Photoshop", "IrfanView"]);
        assert_eq!(list[0].path, "custom.exe");
        assert!(!list[1].is_active);
        assert_eq!(parse_quote_string(r#" "C:\a b\x.exe" "%1""#), r"C:\a b\x.exe");
        assert_eq!(parse_quote_string(" plain.exe "), "plain.exe");
    }

    #[test]
    fn a_missing_program_or_input_runs_nothing() {
        let a = ExternalProgram::new("Nothing", "Z:\\no\\such\\program.exe");
        assert_eq!(a.run("x.png"), None);
        let b = ExternalProgram::new("Empty", "");
        assert_eq!(b.run("x.png"), None);
    }
}
