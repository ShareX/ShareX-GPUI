//! `{json:...}` and `{regex:...}` against what the C# app returns for the same input (#1763).
//!
//! `fixtures/custom_functions_dotnet.json` holds each case with .NET's result: Newtonsoft.Json 13.0.4
//! `JToken.Parse(input).SelectToken("$." + path)` cast to `string`, and .NET 11 `Regex.Match(input, pattern)` then
//! `Groups[group].Value`, as `CustomUploaderFunctionJson` and `CustomUploaderFunctionRegex` run them. To make it again,
//! run the same calls in a .NET console app over the cases and write `OK <value>`, `NULL` or `ERR <exception>`.

use serde_json::Value;
use sharex_uploaders::custom::syntax::Parser;
use sharex_uploaders::http::ResponseInfo;

/// Cases where Rust is more lenient than .NET on purpose: `[-1]` counts from the end,
/// `["name"]` and `"text"` take double quotes, and an object or array is its JSON text instead of an error.
const LENIENT: &[&str] = &["files[-1].url", "data[\"link\"]", "files[?(@.name == \"b.jpg\")].url", "data", "files[0]"];

/// .NET-only regex constructs Rust can't run: they fail with an error instead.
const UNSUPPORTED: &[&str] = &[r"(?<open>\()[^()]*(?<close-open>\))", r"(?<-open>x)", r#"(?<=h\w+=")[^"]+"#];

/// The custom uploader syntax escapes: `\` before `\ { } |` keeps them in a parameter.
fn escape(text: &str) -> String {
    text.chars().fold(String::new(), |mut s, c| {
        if matches!(c, '\\' | '{' | '}' | '|') {
            s.push('\\');
        }
        s.push(c);
        s
    })
}

#[test]
fn json_and_regex_match_dotnet() {
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/custom_functions_dotnet.json")).unwrap();
    let inputs: Vec<&str> = fixture["inputs"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in fixture["cases"].as_array().unwrap() {
        let input = inputs[case["input"].as_u64().unwrap() as usize];
        let dotnet = case["dotnet"].as_str().unwrap();
        let (syntax, label) = match case.get("json") {
            Some(path) => (format!("{{json:{}}}", escape(path.as_str().unwrap())), path.as_str().unwrap().to_string()),
            None => {
                let pattern = case["regex"].as_str().unwrap();
                let group = case["group"].as_str().unwrap();
                (format!("{{regex:{}|{}}}", escape(pattern), escape(group)), pattern.to_string())
            }
        };
        if LENIENT.contains(&label.as_str()) || UNSUPPORTED.contains(&label.as_str()) {
            continue;
        }
        let parser = Parser { response: Some(ResponseInfo { status: 200, text: input.into(), ..Default::default() }), ..Default::default() };
        let rust = match parser.parse(&syntax) {
            Ok(value) => value,
            Err(_) => "ERR".into(),
        };
        // `NULL` and an empty value both leave the URL empty.
        let expected = match dotnet {
            "NULL" => "",
            d if d.starts_with("ERR") => "ERR",
            d => d.strip_prefix("OK ").unwrap(),
        };
        checked += 1;
        if rust != expected {
            failures.push(format!("{syntax}\n    .NET: {dotnet}\n    Rust: {rust}"));
        }
    }
    assert!(checked > 270, "only {checked} cases ran");
    assert!(failures.is_empty(), "{} of {checked} cases differ from .NET:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn lenient_and_unsupported_cases() {
    let parser = |text: &str| Parser { response: Some(ResponseInfo { status: 200, text: text.into(), ..Default::default() }), ..Default::default() };
    let json = parser(r#"{"files":[{"url":"a"},{"url":"b"}],"data":{"link":"l"}}"#);
    assert_eq!(json.parse("{json:files[-1].url}").unwrap(), "b");
    assert_eq!(json.parse(r#"{json:data["link"]}"#).unwrap(), "l");
    assert_eq!(json.parse(r#"{json:$[\"data\"].link}"#).unwrap(), "l");
    let html = parser("(a)");
    let error = html.parse(r"{regex:(?<open>\\()[^()]*(?<close-open>\\))}").unwrap_err();
    assert!(error.contains("balancing groups"), "{error}");
    // A variable-length lookbehind, which .NET and `fancy_regex` 0.21 both match.
    assert_eq!(html.parse(r"{regex:(?<=\\(\\w+)\\)}").unwrap(), ")");
}
