//! `ShareXSyntaxParser` and `ShareXCustomUploaderSyntaxParser`: `{function:param|param}` syntax with `\` escapes,
//! and the custom uploader functions (`response`, `json`, `xml`, `regex`, `header`, `filename`, `input`, ...).

use crate::http::ResponseInfo;
use crate::url;
use base64::Engine;
use sharex_l10n::{tr, uploaders as s};
use std::sync::Arc;

/// Result submitted from the Send email dialog (`EmailWindowResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailPromptResult {
    pub to_email: String,
    pub subject: String,
    pub body: String,
}

/// The title, description and visibility of a YouTube upload (`YouTubeVideoOptionsWindowResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YouTubeVideoOptions {
    pub title: String,
    pub description: String,
    pub visibility: crate::config::YouTubeVideoPrivacy,
}

/// One destination instance offered by the per-upload picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstancePickerOption {
    pub id: String,
    pub name: String,
    pub uploader: String,
}

/// What the picker shows when a routed instance cannot take an upload (R008 §3.3, §3.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstancePickerPrompt {
    pub file_name: String,
    /// The route that matched (`Videos`, `PNG`, ...).
    pub route_label: String,
    /// The instance the route points to.
    pub target_name: String,
    /// Why it cannot be used: missing, removed or invalid settings.
    pub reason: String,
    /// Instances that accept the file and are configured, for this one upload.
    pub compatible_instances: Vec<InstancePickerOption>,
}

/// Asks the user something while uploading or parsing (`{inputbox}`, `{select}`, `{outputbox}`, `EmailWindow`).
/// Without a UI, input boxes return their default text, selections the first value, and output boxes show nothing.
pub trait Interaction: Send + Sync {
    fn input_box(&self, _title: &str, default: &str) -> Option<String> {
        Some(default.to_string())
    }

    fn select(&self, values: &[String]) -> Option<String> {
        values.first().cloned()
    }

    fn output_box(&self, _title: &str, _text: &str) {}

    /// Opens the Send email prompt (`EmailWindow`) pre-filled with `(to_email, subject, body)`.
    /// Returns `None` when cancelled or when no UI is available.
    fn email_dialog(&self, _to_email: &str, _subject: &str, _body: &str) -> Option<EmailPromptResult> {
        None
    }

    /// The per-upload picker: returns the id of the instance chosen for this one upload (the route is not
    /// changed), or `None` when cancelled or when no UI is available.
    fn pick_instance(&self, _prompt: &InstancePickerPrompt) -> Option<String> {
        None
    }

    /// Opens the YouTube video options prompt (`YouTubeVideoOptionsWindow`) with `options`, before a YouTube upload
    /// when `YouTubeShowDialog` is on. Returns what was confirmed, or `None` when cancelled; without a UI the options
    /// go as they are.
    fn youtube_video_options(&self, options: &YouTubeVideoOptions) -> Option<YouTubeVideoOptions> {
        Some(options.clone())
    }
}

/// No user interaction: input boxes return their default text and selections the first value.
pub struct NoInteraction;

impl Interaction for NoInteraction {}

#[derive(Clone)]
pub struct Parser {
    pub file_name: String,
    pub input: String,
    pub response: Option<ResponseInfo>,
    /// URL-encode the file name and input.
    pub url_encode: bool,
    /// Run the name parser (`%y`, `%mo`, ...) on the text first.
    pub use_name_parser: bool,
    pub interaction: Arc<dyn Interaction>,
}

impl Default for Parser {
    fn default() -> Self {
        Self { file_name: String::new(), input: String::new(), response: None, url_encode: false, use_name_parser: false, interaction: Arc::new(NoInteraction) }
    }
}

type Result<T> = std::result::Result<T, String>;

impl Parser {
    pub fn parse(&self, text: &str) -> Result<String> {
        if text.is_empty() {
            return Ok(String::new());
        }
        let text = if self.use_name_parser { name_parse_escaped(text) } else { text.to_string() };
        let chars: Vec<char> = text.chars().collect();
        let (out, _) = self.parse_at(&chars, false, 0)?;
        Ok(out)
    }

    fn parse_at(&self, text: &[char], is_function: bool, start: usize) -> Result<(String, usize)> {
        let mut out = String::new();
        let mut escape = false;
        let mut i = start;
        while i < text.len() {
            let c = text[i];
            if !escape {
                if c == '{' {
                    let (parsed, end) = self.parse_at(text, true, i + 1)?;
                    out.push_str(&parsed);
                    i = end + 1;
                    continue;
                } else if c == '}' || c == '|' {
                    break;
                } else if c == '\\' {
                    escape = true;
                    i += 1;
                    continue;
                } else if is_function && c == ':' {
                    let mut parameters = Vec::new();
                    loop {
                        let (parsed, end) = self.parse_at(text, false, i + 1)?;
                        parameters.push(parsed);
                        i = end;
                        if !(i < text.len() && text[i] == '|') {
                            break;
                        }
                    }
                    return Ok((self.call(&out, Some(&parameters))?, i));
                }
            }
            escape = false;
            out.push(c);
            i += 1;
        }
        if is_function {
            return Ok((self.call(&out, None)?, i));
        }
        Ok((out, i))
    }

    fn response_text(&self) -> String {
        self.response.as_ref().map(|r| r.text.clone()).unwrap_or_default()
    }

    fn call(&self, name: &str, parameters: Option<&[String]>) -> Result<String> {
        if name.is_empty() {
            return Err(tr(s::CustomUploaderParser_Function_name_cannot_be_empty).into());
        }
        let p = parameters.unwrap_or(&[]);
        let need = |n: usize, canonical: &str| -> Result<()> {
            if p.len() < n {
                Err(tr(s::CustomUploaderParser_Minimum_parameter_count).replace("{0}", canonical).replace("{1}", &n.to_string()))
            } else {
                Ok(())
            }
        };
        let encode = |v: &str| if self.url_encode { url::url_encode(v, false) } else { v.to_string() };
        Ok(match name.to_lowercase().as_str() {
            "response" => self.response_text(),
            "responseurl" => self.response.as_ref().map(|r| r.url.clone()).unwrap_or_default(),
            "filename" => encode(&self.file_name),
            "input" => encode(&self.input),
            "header" => {
                need(1, "header")?;
                self.response.as_ref().and_then(|r| r.header(&p[0]).map(str::to_string)).unwrap_or_default()
            }
            "base64" => {
                need(1, "base64")?;
                if p[0].is_empty() { String::new() } else { base64::engine::general_purpose::STANDARD.encode(p[0].as_bytes()) }
            }
            "random" => {
                need(2, "random")?;
                p[fastrand::usize(..p.len())].clone()
            }
            "select" => {
                need(1, "select")?;
                let values: Vec<String> = p.iter().filter(|v| !v.is_empty()).cloned().collect();
                if values.is_empty() { String::new() } else { self.interaction.select(&values).unwrap_or_default() }
            }
            "inputbox" | "prompt" => {
                let title = p.first().map(String::as_str).unwrap_or("Input");
                let default = p.get(1).map(String::as_str).unwrap_or("");
                self.interaction.input_box(title, default).unwrap_or_default()
            }
            "outputbox" => {
                need(1, "outputbox")?;
                let (title, text) = if p.len() > 1 { (p[0].as_str(), p[1].as_str()) } else { ("", p[0].as_str()) };
                if !text.is_empty() {
                    self.interaction.output_box(if title.is_empty() { "Output" } else { title }, text);
                }
                String::new()
            }
            "json" => {
                need(1, "json")?;
                let (input, path) = if p.len() > 1 { (p[0].clone(), p[1].as_str()) } else { (self.response_text(), p[0].as_str()) };
                if input.is_empty() || path.is_empty() {
                    String::new()
                } else {
                    let value: serde_json::Value = super::lenient_json::from_str(&input).map_err(|e| format!("JSON: {e}"))?;
                    super::jsonpath::select(&value, path)?.map(super::jsonpath::to_string).unwrap_or_default()
                }
            }
            "xml" => {
                need(1, "xml")?;
                let (input, path) = if p.len() > 1 { (p[0].clone(), p[1].as_str()) } else { (self.response_text(), p[0].as_str()) };
                if input.is_empty() || path.is_empty() { String::new() } else { super::xpath::select(&input, path)?.unwrap_or_default() }
            }
            "regex" => {
                need(1, "regex")?;
                let (input, pattern, group) = if p.len() > 2 {
                    (p[0].clone(), p[1].as_str(), p[2].as_str())
                } else {
                    (self.response_text(), p[0].as_str(), p.get(1).map(String::as_str).unwrap_or(""))
                };
                if input.is_empty() || pattern.is_empty() {
                    String::new()
                } else {
                    super::dotnet_regex::DotNetRegex::new(pattern)?.match_group(&input, group)?.unwrap_or_default()
                }
            }
            other => return Err(tr(s::CustomUploaderParser_Invalid_function_name).replace("{0}", other)),
        })
    }
}

/// Runs the name parser on text where `\\` and `\%` are escapes that it must leave alone (`EscapeHelper` with
/// `KeepEscapeCharacter`).
fn name_parse_escaped(text: &str) -> String {
    let backslash = format!("\u{1}{:016x}", fastrand::u64(..));
    let percent = format!("\u{2}{:016x}", fastrand::u64(..));
    let protected = text.replace("\\\\", &backslash).replace("\\%", &percent);
    let mut parser = sharex_core::name_parser::NameParser::new(sharex_core::name_parser::NameParserType::Text);
    parser.allow_file_read = false;
    parser.parse(&protected).replace(&percent, "\\%").replace(&backslash, "\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_response(text: &str) -> Parser {
        Parser {
            response: Some(ResponseInfo { status: 200, text: text.into(), headers: vec![("Location".into(), "https://x/y".into())], ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn syntax() {
        let p = with_response(r#"{"files":[{"url":"https://a.b/c.png","n":5}],"ok":true}"#);
        assert_eq!(p.parse("{json:files[0].url}").unwrap(), "https://a.b/c.png");
        assert_eq!(p.parse("{json:$.files[0].n}").unwrap(), "5");
        assert_eq!(p.parse("{json:ok}").unwrap(), "True");
        assert_eq!(p.parse("x{header:location}y").unwrap(), "xhttps://x/yy");
        assert_eq!(p.parse(r"a\{b\}").unwrap(), "a{b}");
        assert_eq!(p.parse("{json:{response}|files[0].url}").unwrap(), "https://a.b/c.png");
        assert_eq!(p.parse("Basic {base64:user:pass}").unwrap(), "Basic dXNlcjpwYXNz");
        let r = with_response(r#"<a href="https://q/r">x</a>"#);
        assert_eq!(r.parse(r#"{regex:href="(.+?)"|1}"#).unwrap(), "https://q/r");
        assert_eq!(r.parse(r#"{regex:(?<=href=").+?(?=")}"#).unwrap(), "https://q/r");
        assert_eq!(r.parse(r#"{regex:href="(?<url>.+?)"|url}"#).unwrap(), "https://q/r");
        let x = with_response("<files><file><url>u1</url></file><file><url>u2</url></file></files>");
        assert_eq!(x.parse("{xml:/files/file[2]/url}").unwrap(), "u2");
        assert_eq!(with_response("{'url': 'https://q/r',}").parse("{json:url}").unwrap(), "https://q/r");
        assert!(p.parse("{nope}").is_err());
        let f = Parser { file_name: "a b.png".into(), url_encode: true, ..Default::default() };
        assert_eq!(f.parse("{filename}").unwrap(), "a%20b.png");
    }
}
