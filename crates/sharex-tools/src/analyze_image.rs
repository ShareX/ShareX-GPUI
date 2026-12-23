//! Analyze image (`ShareX.Tools/Tools/AnalyzeImage`: `AnalyzeImageService`, `AIProviderFactory`, `OpenAIProvider`,
//! `OpenAILegacyProvider`, `GeminiProvider`, `OpenRouterProvider`): the requests that ask an AI provider about an
//! image, and the reading of its answers. Sending them is the app's (through `sharex-uploaders`' HTTP client), so this
//! is tested without a network. The window is in `sharex-app`.

use base64::Engine;
use image::RgbaImage;
use serde_json::{json, Value};
use std::path::Path;

/// `AIProvider`, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    OpenAI,
    Gemini,
    OpenRouter,
    OpenAILegacy,
}

/// What a request needs from `AIOptions`.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub provider: Option<Provider>,
    pub openai_api_key: String,
    pub openai_model: String,
    pub openai_custom_url: String,
    pub openai_reasoning_effort: String,
    pub openai_verbosity: String,
    pub gemini_api_key: String,
    pub gemini_model: String,
    pub openrouter_api_key: String,
    pub openrouter_model: String,
}

impl Settings {
    /// `AIOptions.HasAPIKey`.
    pub fn has_api_key(&self) -> bool {
        match self.provider {
            Some(Provider::OpenAI | Provider::OpenAILegacy) => !self.openai_api_key.trim().is_empty(),
            Some(Provider::Gemini) => !self.gemini_api_key.trim().is_empty(),
            Some(Provider::OpenRouter) => !self.openrouter_api_key.trim().is_empty(),
            None => false,
        }
    }
}

/// An HTTP request to send: a GET without a body, or a JSON POST.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The JSON body of a POST; `None` is a GET.
    pub body: Option<String>,
}

/// The image to analyze: a file (`_imagePath`), or a captured region (`_imageData`).
pub enum Source<'a> {
    File(&'a Path),
    Image(&'a RgbaImage),
}

/// `URLHelpers.CombineURL`: the two parts joined by exactly one `/`.
pub fn combine_url(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (true, false) => b.to_string(),
        (false, true) => a.to_string(),
        _ => format!("{}/{}", a.strip_suffix('/').unwrap_or(a), b.strip_prefix('/').unwrap_or(b)),
    }
}

/// `SkiaImageHelpers.SaveJPEG(image, stream, 90)`: Skia's JPEG encoder ignores the alpha of the premultiplied pixels,
/// so a transparent pixel comes out black.
fn jpeg(image: &RgbaImage) -> anyhow::Result<Vec<u8>> {
    crate::image_converter::jpeg::encode(image, [0, 0, 0], crate::image_converter::jpeg::Sampling::Halved, 90)
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// An image as it goes into a request.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodedImage {
    pub mime: &'static str,
    pub base64: String,
}

impl EncodedImage {
    fn new(mime: &'static str, bytes: &[u8]) -> Self {
        Self { mime, base64: base64(bytes) }
    }

    fn data_uri(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.base64)
    }
}

/// The type of a file that every provider reads as it is: they compare it with what the request says and refuse an image
/// called something else.
fn sent_as_is(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("image/png"),
        image::ImageFormat::Jpeg => Some("image/jpeg"),
        image::ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

/// The image as the provider takes it: OpenAI (both APIs) the decoded image as a JPEG of quality 90; Gemini and
/// OpenRouter the file as it is on disk (`ImageFileToBase64`), or a PNG of a captured region or of a file in a format
/// they don't read. C# calls every file a PNG.
pub fn encoded_image(provider: Provider, source: &Source) -> anyhow::Result<EncodedImage> {
    let png = |image: &RgbaImage| anyhow::Ok(EncodedImage::new("image/png", &sharex_imaging::encode(image, image::ImageFormat::Png, 100)?));
    match provider {
        Provider::OpenAI | Provider::OpenAILegacy => {
            let bytes = match source {
                Source::File(path) => jpeg(&sharex_imaging::load_image(path)?)?,
                Source::Image(image) => jpeg(image)?,
            };
            Ok(EncodedImage::new("image/jpeg", &bytes))
        }
        Provider::Gemini | Provider::OpenRouter => match source {
            Source::File(path) => {
                let bytes = std::fs::read(path)?;
                match sent_as_is(&bytes) {
                    Some(mime) => Ok(EncodedImage::new(mime, &bytes)),
                    None => png(&sharex_imaging::load_image(path)?),
                }
            }
            Source::Image(image) => png(image),
        },
    }
}

fn bearer(key: &str) -> (String, String) {
    // Pasted with a space or a line end around it, as `models_request` also takes it.
    ("Authorization".to_string(), format!("Bearer {}", key.trim()))
}

/// The custom base URL, without the space or line end it was pasted with, or `https://api.openai.com` when there is none.
fn openai_base(custom_url: &str) -> &str {
    let url = custom_url.trim();
    if url.is_empty() { "https://api.openai.com" } else { url }
}

/// The provider's endpoint for `path` under [`openai_base`], unless the custom URL already ends with it.
fn openai_url(custom_url: &str, path: &str) -> String {
    let url = openai_base(custom_url);
    if url.ends_with(path) { url.to_string() } else { combine_url(url, path) }
}

/// The effort "minimal" stands for with an OpenAI `model`, as a value it doesn't know is an error: gpt-5 takes "minimal"
/// itself, gpt-5.x "none" in its place, and "low" is the least that every model from gpt-6 on takes.
fn least_effort(model: &str) -> &'static str {
    let model = model.to_ascii_lowercase();
    let Some(version) = model.strip_prefix("gpt-") else { return "minimal" };
    let major: u32 = version.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse().ok()).unwrap_or(0);
    match major {
        6.. => "low",
        5 if version.starts_with("5.") => "none",
        _ => "minimal",
    }
}

/// The most tokens OpenRouter's answer takes. A model that reasons spends them on that first: with C#'s 1024 it could
/// use them all up and answer nothing.
const OPENROUTER_MAX_TOKENS: u32 = 8192;

/// `IAIProvider.AnalyzeImage`: the request that asks about `image` (from [`encoded_image`]) with `prompt`, an empty
/// prompt asking the default question (`default_prompt`, "What is in this image?").
pub fn analyze_request(provider: Provider, s: &Settings, prompt: &str, default_prompt: &str, image: &EncodedImage) -> Request {
    let input = if prompt.is_empty() { default_prompt } else { prompt };
    match provider {
        Provider::OpenAI => {
            // No effort is "minimal", no verbosity "medium".
            let effort = if s.openai_reasoning_effort.is_empty() { "minimal" } else { s.openai_reasoning_effort.as_str() };
            let verbosity = if s.openai_verbosity.is_empty() { "medium" } else { s.openai_verbosity.as_str() };
            let effort = if effort.eq_ignore_ascii_case("minimal") { least_effort(&s.openai_model) } else { effort };
            let body = json!({
                "model": s.openai_model,
                "reasoning": { "effort": effort },
                "input": [{ "role": "user", "content": [
                    { "type": "input_text", "text": input },
                    { "type": "input_image", "image_url": image.data_uri() },
                ]}],
                "text": { "verbosity": verbosity },
                "store": false,
            });
            Request { url: openai_url(&s.openai_custom_url, "/v1/responses"), headers: vec![bearer(&s.openai_api_key)], body: Some(body.to_string()) }
        }
        Provider::OpenAILegacy => {
            let body = json!({
                "model": s.openai_model,
                "messages": [{ "role": "user", "content": [
                    { "type": "text", "text": input },
                    { "type": "image_url", "image_url": { "url": image.data_uri() } },
                ]}],
            });
            Request { url: openai_url(&s.openai_custom_url, "/v1/chat/completions"), headers: vec![bearer(&s.openai_api_key)], body: Some(body.to_string()) }
        }
        Provider::Gemini => {
            let body = json!({
                "contents": [{ "parts": [
                    { "text": input },
                    { "inline_data": { "mime_type": image.mime, "data": image.base64 } },
                ]}],
            });
            Request {
                url: format!("https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}", s.gemini_model, crate::ocr::url_encode(s.gemini_api_key.trim())),
                headers: Vec::new(),
                body: Some(body.to_string()),
            }
        }
        Provider::OpenRouter => {
            let body = json!({
                "model": s.openrouter_model,
                "messages": [{ "role": "user", "content": [
                    { "type": "text", "text": input },
                    { "type": "image_url", "image_url": { "url": image.data_uri() } },
                ]}],
                "max_tokens": OPENROUTER_MAX_TOKENS,
            });
            Request { url: "https://openrouter.ai/api/v1/chat/completions".into(), headers: vec![bearer(&s.openrouter_api_key)], body: Some(body.to_string()) }
        }
    }
}

/// Why a provider's answer gave no text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerError {
    /// OpenAI's `EnsureSuccessStatusCode`: the status and its reason.
    Status(u16, String),
    /// Gemini's or OpenRouter's error answer: its body, for `GeminiProvider_API_error` / `OpenRouterProvider_API_error`.
    Api(Provider, String),
    /// The answer isn't the JSON the provider sends.
    Invalid,
}

impl std::fmt::Display for AnswerError {
    /// `HttpRequestException`'s message; the API errors are formatted by the window, which has the strings.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnswerError::Status(code, reason) => write!(f, "Response status code does not indicate success: {code} ({reason})."),
            AnswerError::Api(_, body) => f.write_str(body),
            AnswerError::Invalid => f.write_str("The response could not be read."),
        }
    }
}

fn text_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut v = v;
    for key in path {
        v = match key.parse::<usize>() {
            Ok(i) => v.get(i)?,
            Err(_) => v.get(*key)?,
        };
    }
    v.as_str()
}

/// C#'s `dynamic` walk to a text: a missing object or item on the way fails, a null text is empty.
fn present_text(v: &Value, path: &[&str]) -> Result<String, AnswerError> {
    let (last, parents) = path.split_last().ok_or(AnswerError::Invalid)?;
    let mut node = v;
    for key in parents {
        node = match key.parse::<usize>() {
            Ok(i) => node.get(i),
            Err(_) => node.get(*key),
        }
        .filter(|n| !n.is_null())
        .ok_or(AnswerError::Invalid)?;
    }
    match node.get(*last) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Null) | None if node.is_object() => Ok(String::new()),
        _ => Err(AnswerError::Invalid),
    }
}

/// The text of a provider's answer to [`analyze_request`]: OpenAI's first output with text (empty when none),
/// OpenAI legacy's first choice (empty when none), Gemini's first candidate's first part, OpenRouter's first choice.
pub fn parse_answer(provider: Provider, status: u16, reason: &str, body: &str) -> Result<String, AnswerError> {
    let ok = (200..300).contains(&status);
    match provider {
        Provider::OpenAI | Provider::OpenAILegacy if !ok => return Err(AnswerError::Status(status, reason.to_string())),
        Provider::Gemini | Provider::OpenRouter if !ok => return Err(AnswerError::Api(provider, body.to_string())),
        _ => {}
    }
    let v: Value = serde_json::from_str(body).map_err(|_| AnswerError::Invalid)?;
    match provider {
        Provider::OpenAI => {
            let outputs = v.get("output").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(outputs.iter().filter_map(|o| text_at(o, &["content", "0", "text"])).find(|t| !t.is_empty()).unwrap_or_default().to_string())
        }
        Provider::OpenAILegacy => Ok(text_at(&v, &["choices", "0", "message", "content"]).unwrap_or_default().to_string()),
        Provider::Gemini => present_text(&v, &["candidates", "0", "content", "parts", "0", "text"]),
        Provider::OpenRouter => present_text(&v, &["choices", "0", "message", "content"]),
    }
}

/// Why `CreateModelsRequest` made no request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingKey {
    OpenAI,
    Gemini,
    OpenRouter,
    /// No provider chosen.
    Provider,
}

/// `CreateModelsRequest`: the provider's model list, which Test connection and Load models ask for.
pub fn models_request(s: &Settings) -> Result<Request, MissingKey> {
    match s.provider {
        Some(Provider::OpenAI | Provider::OpenAILegacy) => {
            if s.openai_api_key.trim().is_empty() {
                return Err(MissingKey::OpenAI);
            }
            Ok(Request { url: combine_url(openai_base(&s.openai_custom_url), "v1/models"), headers: vec![bearer(&s.openai_api_key)], body: None })
        }
        Some(Provider::Gemini) => {
            if s.gemini_api_key.trim().is_empty() {
                return Err(MissingKey::Gemini);
            }
            let key: String = crate::ocr::url_encode(s.gemini_api_key.trim());
            Ok(Request { url: format!("https://generativelanguage.googleapis.com/v1beta/models?key={key}"), headers: Vec::new(), body: None })
        }
        Some(Provider::OpenRouter) => {
            if s.openrouter_api_key.trim().is_empty() {
                return Err(MissingKey::OpenRouter);
            }
            Ok(Request { url: "https://openrouter.ai/api/v1/models".into(), headers: vec![bearer(&s.openrouter_api_key)], body: None })
        }
        None => Err(MissingKey::Provider),
    }
}

/// `TestConnectionAsync`'s message for a failed answer: the reason (else the status), then up to 200 characters of
/// the body.
pub fn connection_failure(status: u16, reason: &str, body: &str) -> String {
    let mut summary = if reason.trim().is_empty() { status.to_string() } else { reason.to_string() };
    if !body.trim().is_empty() {
        let chars: Vec<char> = body.chars().collect();
        let shown: String = if chars.len() > 200 { chars[..200].iter().collect::<String>() + "..." } else { body.to_string() };
        summary.push_str(": ");
        summary.push_str(&shown);
    }
    summary
}

/// `LoadModelsAsync`: the `id` of every model in an OpenAI `/v1/models` answer, sorted ignoring case.
pub fn parse_models(body: &str) -> anyhow::Result<Vec<String>> {
    let v: Value = serde_json::from_str(body)?;
    let data = v.get("data").and_then(Value::as_array).ok_or_else(|| anyhow::anyhow!("The given key was not present in the dictionary."))?;
    let mut ids: Vec<String> = data.iter().filter_map(|m| m.get("id").and_then(Value::as_str)).filter(|id| !id.trim().is_empty()).map(str::to_string).collect();
    ids.sort_by_key(|a| a.to_lowercase());
    Ok(ids)
}

/// `AnalyzeImageOptionsViewModel.OpenAPIKeyPage`: where the provider hands out API keys.
pub fn api_key_page(provider: Provider) -> &'static str {
    match provider {
        Provider::OpenAI | Provider::OpenAILegacy => "https://platform.openai.com/api-keys",
        Provider::Gemini => "https://aistudio.google.com/app/apikey",
        Provider::OpenRouter => "https://openrouter.ai/keys",
    }
}

/// The models the options window offers before any are loaded, the saved one added when it isn't among them. All read
/// images, and the defaults of `AIOptions` are among them. Current as of December 2026.
pub fn suggested_models(provider: Provider, current: &str) -> Vec<String> {
    let base: &[&str] = match provider {
        Provider::OpenAI | Provider::OpenAILegacy => &["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.1-terra", "gpt-6-luna"],
        Provider::Gemini => &["gemini-4-carbon", "gemini-4-neon", "gemini-helium", "gemini-3.8-flash", "gemini-3.5-flash-lite"],
        Provider::OpenRouter => &["openai/gpt-6.2-sol", "anthropic/claude-opus-5.6", "anthropic/claude-sonnet-5.6", "google/gemini-4-neon", "google/gemini-3.8-flash"],
    };
    let mut models: Vec<String> = base.iter().map(|m| m.to_string()).collect();
    if !current.trim().is_empty() && !models.iter().any(|m| m == current) {
        models.push(current.to_string());
    }
    models
}

/// `ReasoningEfforts` and `VerbosityLevels`.
pub const REASONING_EFFORTS: [&str; 4] = ["minimal", "low", "medium", "high"];
pub const VERBOSITY_LEVELS: [&str; 3] = ["low", "medium", "high"];

/// `string.ReplaceLineEndings("\r\n")`: every line ending (CR LF, CR, LF, NEL, LS, PS, FF) as CR LF.
pub fn crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{0C}' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_custom_url_is_read_without_its_spaces() {
        assert_eq!(openai_url(" ", "/v1/responses"), "https://api.openai.com/v1/responses");
        assert_eq!(openai_url("http://localhost:1234 \n", "/v1/responses"), "http://localhost:1234/v1/responses");
        let s = Settings { openai_custom_url: " http://localhost:1234/".into(), ..settings(Provider::OpenAI) };
        assert_eq!(models_request(&s).unwrap().url, "http://localhost:1234/v1/models");
    }

    fn settings(provider: Provider) -> Settings {
        Settings {
            provider: Some(provider),
            openai_api_key: "sk-1".into(),
            openai_model: "gpt-5-mini".into(),
            openai_reasoning_effort: "minimal".into(),
            openai_verbosity: "medium".into(),
            gemini_api_key: "g k".into(),
            gemini_model: "gemini-2.0-flash".into(),
            openrouter_api_key: "or".into(),
            openrouter_model: "openai/gpt-4o".into(),
            ..Default::default()
        }
    }

    #[test]
    fn urls_are_combined_with_one_slash() {
        assert_eq!(combine_url("https://a.com/", "/v1/models"), "https://a.com/v1/models");
        assert_eq!(combine_url("https://a.com", "v1/models"), "https://a.com/v1/models");
        assert_eq!(combine_url("", "x"), "x");
        assert_eq!(openai_url("", "/v1/responses"), "https://api.openai.com/v1/responses");
        assert_eq!(openai_url("http://localhost:1234/v1/responses", "/v1/responses"), "http://localhost:1234/v1/responses");
        assert_eq!(openai_url("http://localhost:1234/", "/v1/chat/completions"), "http://localhost:1234/v1/chat/completions");
    }

    fn encoded(mime: &'static str, base64: &str) -> EncodedImage {
        EncodedImage { mime, base64: base64.into() }
    }

    #[test]
    fn the_openai_request_is_the_responses_api_with_effort_and_verbosity() {
        let r = analyze_request(Provider::OpenAI, &settings(Provider::OpenAI), "", "What is in this image?", &encoded("image/jpeg", "AA"));
        assert_eq!(r.url, "https://api.openai.com/v1/responses");
        assert_eq!(r.headers, vec![("Authorization".to_string(), "Bearer sk-1".to_string())]);
        let v: Value = serde_json::from_str(r.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["model"], "gpt-5-mini");
        assert_eq!(v["reasoning"]["effort"], "minimal");
        assert_eq!(v["text"]["verbosity"], "medium");
        assert_eq!(v["store"], false);
        assert_eq!(v["input"][0]["content"][0], json!({ "type": "input_text", "text": "What is in this image?" }));
        assert_eq!(v["input"][0]["content"][1], json!({ "type": "input_image", "image_url": "data:image/jpeg;base64,AA" }));
        // gpt-5.x: minimal becomes none.
        let mut s = settings(Provider::OpenAI);
        s.openai_model = "GPT-5.2".into();
        let image = encoded("image/jpeg", "x");
        let v: Value = serde_json::from_str(analyze_request(Provider::OpenAI, &s, "hi", "", &image).body.as_deref().unwrap()).unwrap();
        assert_eq!(v["reasoning"]["effort"], "none");
        s.openai_reasoning_effort = String::new();
        s.openai_verbosity = String::new();
        let v: Value = serde_json::from_str(analyze_request(Provider::OpenAI, &s, "hi", "", &image).body.as_deref().unwrap()).unwrap();
        assert_eq!((v["reasoning"]["effort"].as_str(), v["text"]["verbosity"].as_str()), (Some("none"), Some("medium")));
        s.openai_reasoning_effort = "high".into();
        // A key pasted with a line end is the key without it.
        s.openai_api_key = "sk-1\n".into();
        let r = analyze_request(Provider::OpenAI, &s, "hi", "", &image);
        assert_eq!(r.headers[0].1, "Bearer sk-1");
        let v: Value = serde_json::from_str(r.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["reasoning"]["effort"], "high");
    }

    #[test]
    fn the_least_effort_is_one_the_model_takes() {
        for (model, effort) in [
            ("gpt-5", "minimal"),
            ("gpt-5-mini", "minimal"),
            ("gpt-5.2", "none"),
            ("gpt-6-luna", "low"),
            ("GPT-6.3-astra", "low"),
            ("gpt-10", "low"),
            ("gpt-4o", "minimal"),
            ("my-model", "minimal"),
            ("", "minimal"),
        ] {
            assert_eq!(least_effort(model), effort, "{model}");
        }
    }

    #[test]
    fn the_other_providers_requests() {
        let legacy = analyze_request(Provider::OpenAILegacy, &settings(Provider::OpenAILegacy), "Describe", "", &encoded("image/jpeg", "QUJD"));
        assert_eq!(legacy.url, "https://api.openai.com/v1/chat/completions");
        let v: Value = serde_json::from_str(legacy.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["messages"][0]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,QUJD");
        assert!(v.get("max_tokens").is_none());

        let gemini = analyze_request(Provider::Gemini, &settings(Provider::Gemini), "", "What?", &encoded("image/webp", "QUJD"));
        assert_eq!(gemini.url, "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent?key=g%20k");
        assert!(gemini.headers.is_empty());
        let v: Value = serde_json::from_str(gemini.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["contents"][0]["parts"][1]["inline_data"], json!({ "mime_type": "image/webp", "data": "QUJD" }));
        assert_eq!(v["contents"][0]["parts"][0]["text"], "What?", "an empty prompt asks the default question");

        let router = analyze_request(Provider::OpenRouter, &settings(Provider::OpenRouter), "Describe", "", &encoded("image/png", "QUJD"));
        let v: Value = serde_json::from_str(router.body.as_deref().unwrap()).unwrap();
        assert_eq!(v["max_tokens"], 8192);
        assert_eq!(v["messages"][0]["content"][1]["image_url"]["url"], "data:image/png;base64,QUJD");
    }

    #[test]
    fn answers_are_read_per_provider() {
        let openai = r#"{"output":[{"type":"reasoning","content":[]},{"type":"message","content":[{"type":"output_text","text":"A cat."}]}]}"#;
        assert_eq!(parse_answer(Provider::OpenAI, 200, "OK", openai).unwrap(), "A cat.");
        assert_eq!(parse_answer(Provider::OpenAI, 200, "OK", r#"{"output":[]}"#).unwrap(), "");
        assert_eq!(parse_answer(Provider::OpenAI, 401, "Unauthorized", "{}").unwrap_err().to_string(), "Response status code does not indicate success: 401 (Unauthorized).");
        assert_eq!(parse_answer(Provider::OpenAILegacy, 200, "", r#"{"choices":[{"message":{"content":"Dog"}}]}"#).unwrap(), "Dog");
        assert_eq!(parse_answer(Provider::Gemini, 200, "", r#"{"candidates":[{"content":{"parts":[{"text":"Sky"}]}}]}"#).unwrap(), "Sky");
        assert_eq!(parse_answer(Provider::Gemini, 400, "", "bad key"), Err(AnswerError::Api(Provider::Gemini, "bad key".into())));
        assert_eq!(parse_answer(Provider::OpenRouter, 200, "", r#"{"choices":[]}"#), Err(AnswerError::Invalid));
        assert_eq!(parse_answer(Provider::OpenRouter, 200, "", r#"{"choices":[{"message":{"content":null}}]}"#).unwrap(), "");
    }

    #[test]
    fn model_requests_need_a_key() {
        let mut s = settings(Provider::OpenAI);
        s.openai_custom_url = "http://localhost:1234/".into();
        assert_eq!(models_request(&s).unwrap().url, "http://localhost:1234/v1/models");
        s.openai_api_key = "  ".into();
        assert_eq!(models_request(&s), Err(MissingKey::OpenAI));
        assert_eq!(models_request(&settings(Provider::Gemini)).unwrap().url, "https://generativelanguage.googleapis.com/v1beta/models?key=g%20k");
        assert_eq!(models_request(&Settings::default()), Err(MissingKey::Provider));
        assert!(!Settings::default().has_api_key());
        assert!(settings(Provider::OpenRouter).has_api_key());
    }

    #[test]
    fn models_are_sorted_ignoring_case_and_failures_are_summarized() {
        let body = r#"{"data":[{"id":"gpt-5"},{"id":"GPT-4o"},{"id":""},{"id":"dall-e-3"}]}"#;
        assert_eq!(parse_models(body).unwrap(), vec!["dall-e-3", "GPT-4o", "gpt-5"]);
        assert!(parse_models("{}").is_err());
        assert_eq!(connection_failure(401, "Unauthorized", ""), "Unauthorized");
        assert_eq!(connection_failure(500, "", &"x".repeat(250)), format!("500: {}...", "x".repeat(200)));
        assert_eq!(suggested_models(Provider::Gemini, "gemini-1.5-flash-latest").last().unwrap(), "gemini-1.5-flash-latest");
        assert_eq!(suggested_models(Provider::OpenAI, "gpt-6.1-terra").len(), 4);
    }

    #[test]
    fn images_are_encoded_as_each_provider_sends_them() {
        let image = RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 0]));
        let decode = |e: &EncodedImage| base64::engine::general_purpose::STANDARD.decode(&e.base64).unwrap();
        let sent = encoded_image(Provider::OpenAI, &Source::Image(&image)).unwrap();
        assert_eq!(sent.mime, "image/jpeg");
        let jpeg = decode(&sent);
        // Transparent pixels come out black, as Skia's JPEG encoder ignores the alpha.
        let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert!(decoded.get_pixel(1, 1).0.iter().all(|&c| c < 8));
        let sent = encoded_image(Provider::Gemini, &Source::Image(&image)).unwrap();
        assert_eq!((sent.mime, &decode(&sent)[1..4]), ("image/png", &b"PNG"[..]));
        // A file goes as it is under its own type, or as a PNG when the provider doesn't read it.
        let file = sharex_test_support::temp_path("analyze.png");
        std::fs::write(&file, &jpeg).unwrap();
        let sent = encoded_image(Provider::OpenRouter, &Source::File(&file)).unwrap();
        assert_eq!((sent.mime, decode(&sent)), ("image/jpeg", jpeg));
        std::fs::write(&file, sharex_imaging::encode(&image, image::ImageFormat::Bmp, 100).unwrap()).unwrap();
        let sent = encoded_image(Provider::Gemini, &Source::File(&file)).unwrap();
        assert_eq!((sent.mime, &decode(&sent)[1..4]), ("image/png", &b"PNG"[..]));
        assert_eq!(crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
    }
}
