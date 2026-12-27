//! Custom uploaders (`CustomUploaderItem`): `.sxcu` files and the `CustomUploadersList` of the uploaders config,
//! sending the configured request and parsing its response.

mod dotnet_regex;
pub mod jsonpath;
pub mod lenient_json;
pub mod syntax;
pub mod xpath;

use crate::UploadData;
use sharex_core::settings::compat::compare_version;
use crate::http::{self, Body, Job, Method, Multipart, ResponseInfo};
use crate::result::UploadResult;
use crate::url;
use serde::{Deserialize, Serialize};
use sharex_core::{flags_enum, named_enum};
use sharex_l10n::{tr, uploaders as s};
use indexmap::IndexMap;
use std::sync::Arc;
pub use syntax::{EmailPromptResult, InstancePickerOption, InstancePickerPrompt, Interaction, NoInteraction, Parser, YouTubeVideoOptions};

flags_enum! {
    /// What a custom uploader can be used for (`CustomUploaderDestinationType`).
    pub struct CustomUploaderDestinationType {
        ImageUploader = 0,
        TextUploader = 1,
        FileUploader = 2,
        URLShortener = 3,
        URLSharingService = 4,
    }
}

named_enum! {
    pub enum CustomUploaderBody { None, MultipartFormData, FormURLEncoded, JSON, XML, Binary }
}

named_enum! {
    pub enum HttpMethod { GET, POST, PUT, PATCH, DELETE }
}

impl HttpMethod {
    fn method(self) -> Method {
        Method::parse(self.name())
    }
}

/// A text of a `.sxcu` file, or `None` for `null`. ShareX reads a number or `true` where a text belongs as its text, so
/// hand-written files that say `"expires": 24` work.
struct WireText(Option<String>);

impl<'de> Deserialize<'de> for WireText {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct TextVisitor;
        impl serde::de::Visitor<'_> for TextVisitor {
            type Value = WireText;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a text, a number, a boolean or null")
            }

            fn visit_unit<E>(self) -> Result<WireText, E> {
                Ok(WireText(None))
            }

            fn visit_str<E>(self, v: &str) -> Result<WireText, E> {
                Ok(WireText(Some(v.into())))
            }

            fn visit_string<E>(self, v: String) -> Result<WireText, E> {
                Ok(WireText(Some(v)))
            }

            fn visit_bool<E>(self, v: bool) -> Result<WireText, E> {
                Ok(WireText(Some(v.to_string())))
            }

            fn visit_i64<E>(self, v: i64) -> Result<WireText, E> {
                Ok(WireText(Some(v.to_string())))
            }

            fn visit_u64<E>(self, v: u64) -> Result<WireText, E> {
                Ok(WireText(Some(v.to_string())))
            }

            fn visit_f64<E>(self, v: f64) -> Result<WireText, E> {
                Ok(WireText(Some(v.to_string())))
            }
        }
        d.deserialize_any(TextVisitor)
    }
}

/// ShareX writes unset text as `null`; read it as an empty string.
fn null_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(WireText::deserialize(d)?.0.unwrap_or_default())
}

/// The parameters, headers or arguments, with `null` values as empty strings.
fn text_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<IndexMap<String, String>>, D::Error> {
    let map = Option::<IndexMap<String, WireText>>::deserialize(d)?;
    Ok(map.map(|map| map.into_iter().map(|(k, v)| (k, v.0.unwrap_or_default())).collect()))
}

fn is_empty_map(m: &Option<IndexMap<String, String>>) -> bool {
    m.as_ref().is_none_or(|m| m.is_empty())
}

const FIELD_VERSION: u16 = 1 << 0;
const FIELD_DESTINATION_TYPE: u16 = 1 << 1;
const FIELD_REQUEST_URL: u16 = 1 << 2;
const FIELD_BODY: u16 = 1 << 3;
const FIELD_URL: u16 = 1 << 4;
const FIELD_THUMBNAIL_URL: u16 = 1 << 5;
const FIELD_DELETION_URL: u16 = 1 << 6;
const FIELD_ERROR_MESSAGE: u16 = 1 << 7;

/// Tracks unset fields that were explicitly present (`null`, `""`, or `"None"`) when deserialized
/// from JSON so saving `UploadersConfig.json` keeps them in C#'s field order without adding keys
/// that were absent. `.sxcu` export (`CustomUploaderItem::to_json`) resets this so unset fields
/// are omitted as C#'s `DefaultValueHandling.Ignore` + `NullValueHandling.Ignore` does.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WirePresence {
    nulls: u16,
    empties: u16,
}

impl WirePresence {
    fn is_null(self, bit: u16) -> bool {
        self.nulls & bit != 0
    }

    fn is_empty(self, bit: u16) -> bool {
        self.empties & bit != 0
    }

    fn record_str(&mut self, bit: u16, raw: &WireString) {
        match raw {
            WireString::Absent => {}
            WireString::Null => self.nulls |= bit,
            WireString::Value(s) if s.is_empty() => self.empties |= bit,
            WireString::Value(_) => {}
        }
    }

    fn record_empty(&mut self, bit: u16, is_explicit_empty: bool) {
        if is_explicit_empty {
            self.empties |= bit;
        }
    }
}

impl PartialEq for WirePresence {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[derive(Default)]
enum WireString {
    #[default]
    Absent,
    Null,
    Value(String),
}

impl WireString {
    fn into_string(self) -> String {
        match self {
            Self::Value(s) => s,
            Self::Absent | Self::Null => String::new(),
        }
    }
}

impl<'de> Deserialize<'de> for WireString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match WireText::deserialize(d)?.0 {
            Some(s) => Self::Value(s),
            None => Self::Null,
        })
    }
}

#[derive(Default)]
enum WirePresent<T> {
    #[default]
    Absent,
    Present(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for WirePresent<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Self::Present)
    }
}

fn should_serialize_str(value: &str, wire: WirePresence, bit: u16) -> bool {
    !value.is_empty() || wire.is_null(bit) || wire.is_empty(bit)
}

fn serialize_nullable_str<S: serde::ser::SerializeStruct>(
    state: &mut S,
    key: &'static str,
    value: &str,
    wire: WirePresence,
    bit: u16,
) -> Result<(), S::Error> {
    if !value.is_empty() {
        state.serialize_field(key, value)
    } else if wire.is_null(bit) {
        state.serialize_field(key, &None::<&str>)
    } else if wire.is_empty(bit) {
        state.serialize_field(key, "")
    } else {
        Ok(())
    }
}

/// A custom uploader. Field order and names match ShareX's `CustomUploaderItem` (`.sxcu` files
/// and `UploadersConfig.json`).
#[derive(Clone, PartialEq)]
pub struct CustomUploaderItem {
    pub version: String,
    pub name: String,
    pub destination_type: CustomUploaderDestinationType,
    pub request_method: HttpMethod,
    pub request_url: String,
    pub parameters: Option<IndexMap<String, String>>,
    pub headers: Option<IndexMap<String, String>>,
    pub body: CustomUploaderBody,
    pub arguments: Option<IndexMap<String, String>>,
    pub file_form_name: String,
    pub data: String,
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub error_message: String,
    #[doc(hidden)]
    pub wire_presence: WirePresence,
}

fn redact_optional_map(map: Option<&IndexMap<String, String>>) -> Option<std::collections::BTreeMap<&str, &'static str>> {
    map.map(|entries| entries.iter().map(|(k, v)| (k.as_str(), crate::oauth::redact_str(v))).collect())
}

impl std::fmt::Debug for CustomUploaderItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::oauth::redact_str;
        f.debug_struct("CustomUploaderItem")
            .field("version", &self.version)
            .field("name", &self.name)
            .field("destination_type", &self.destination_type)
            .field("request_method", &self.request_method)
            .field("request_url", &redact_str(&self.request_url))
            .field("parameters", &redact_optional_map(self.parameters.as_ref()))
            .field("headers", &redact_optional_map(self.headers.as_ref()))
            .field("body", &self.body)
            .field("arguments", &redact_optional_map(self.arguments.as_ref()))
            .field("file_form_name", &self.file_form_name)
            .field("data", &redact_str(&self.data))
            .field("url", &redact_str(&self.url))
            .field("thumbnail_url", &redact_str(&self.thumbnail_url))
            .field("deletion_url", &redact_str(&self.deletion_url))
            .field("error_message", &redact_str(&self.error_message))
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct WireCustomUploaderItem {
    version: WireString,
    #[serde(deserialize_with = "null_str")]
    name: String,
    destination_type: WirePresent<CustomUploaderDestinationType>,
    request_method: HttpMethod,
    #[serde(rename = "RequestURL")]
    request_url: WireString,
    #[serde(deserialize_with = "text_map")]
    parameters: Option<IndexMap<String, String>>,
    #[serde(deserialize_with = "text_map")]
    headers: Option<IndexMap<String, String>>,
    body: WirePresent<CustomUploaderBody>,
    #[serde(deserialize_with = "text_map")]
    arguments: Option<IndexMap<String, String>>,
    #[serde(deserialize_with = "null_str")]
    file_form_name: String,
    #[serde(deserialize_with = "null_str")]
    data: String,
    #[serde(rename = "URL")]
    url: WireString,
    #[serde(rename = "ThumbnailURL")]
    thumbnail_url: WireString,
    #[serde(rename = "DeletionURL")]
    deletion_url: WireString,
    error_message: WireString,
}

impl Default for WireCustomUploaderItem {
    fn default() -> Self {
        Self {
            version: WireString::Absent,
            name: String::new(),
            destination_type: WirePresent::Absent,
            request_method: HttpMethod::POST,
            request_url: WireString::Absent,
            parameters: None,
            headers: None,
            body: WirePresent::Absent,
            arguments: None,
            file_form_name: String::new(),
            data: String::new(),
            url: WireString::Absent,
            thumbnail_url: WireString::Absent,
            deletion_url: WireString::Absent,
            error_message: WireString::Absent,
        }
    }
}

impl<'de> Deserialize<'de> for CustomUploaderItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WireCustomUploaderItem::deserialize(d)?;
        let mut wire_presence = WirePresence::default();
        wire_presence.record_str(FIELD_VERSION, &raw.version);
        wire_presence.record_str(FIELD_REQUEST_URL, &raw.request_url);
        wire_presence.record_str(FIELD_URL, &raw.url);
        wire_presence.record_str(FIELD_THUMBNAIL_URL, &raw.thumbnail_url);
        wire_presence.record_str(FIELD_DELETION_URL, &raw.deletion_url);
        wire_presence.record_str(FIELD_ERROR_MESSAGE, &raw.error_message);
        let destination_type = match raw.destination_type {
            WirePresent::Absent => CustomUploaderDestinationType::None,
            WirePresent::Present(v) => {
                wire_presence.record_empty(FIELD_DESTINATION_TYPE, v.is_empty());
                v
            }
        };
        let body = match raw.body {
            WirePresent::Absent => CustomUploaderBody::None,
            WirePresent::Present(v) => {
                wire_presence.record_empty(FIELD_BODY, v == CustomUploaderBody::None);
                v
            }
        };
        Ok(Self {
            version: raw.version.into_string(),
            name: raw.name,
            destination_type,
            request_method: raw.request_method,
            request_url: raw.request_url.into_string(),
            parameters: raw.parameters,
            headers: raw.headers,
            body,
            arguments: raw.arguments,
            file_form_name: raw.file_form_name,
            data: raw.data,
            url: raw.url.into_string(),
            thumbnail_url: raw.thumbnail_url.into_string(),
            deletion_url: raw.deletion_url.into_string(),
            error_message: raw.error_message.into_string(),
            wire_presence,
        })
    }
}

impl Serialize for CustomUploaderItem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let wire = self.wire_presence;
        let ser_version = should_serialize_str(&self.version, wire, FIELD_VERSION);
        let ser_name = !self.name.is_empty();
        let ser_dest = !self.destination_type.is_empty() || wire.is_empty(FIELD_DESTINATION_TYPE);
        let ser_req_url = should_serialize_str(&self.request_url, wire, FIELD_REQUEST_URL);
        let ser_params = !is_empty_map(&self.parameters);
        let ser_headers = !is_empty_map(&self.headers);
        let ser_body = self.body != CustomUploaderBody::None || wire.is_empty(FIELD_BODY);
        let ser_args = !is_empty_map(&self.arguments);
        let ser_file_form = !self.file_form_name.is_empty();
        let ser_data = !self.data.is_empty();
        let ser_url = should_serialize_str(&self.url, wire, FIELD_URL);
        let ser_thumb = should_serialize_str(&self.thumbnail_url, wire, FIELD_THUMBNAIL_URL);
        let ser_del = should_serialize_str(&self.deletion_url, wire, FIELD_DELETION_URL);
        let ser_err = should_serialize_str(&self.error_message, wire, FIELD_ERROR_MESSAGE);
        let len = 1
            + usize::from(ser_version)
            + usize::from(ser_name)
            + usize::from(ser_dest)
            + usize::from(ser_req_url)
            + usize::from(ser_params)
            + usize::from(ser_headers)
            + usize::from(ser_body)
            + usize::from(ser_args)
            + usize::from(ser_file_form)
            + usize::from(ser_data)
            + usize::from(ser_url)
            + usize::from(ser_thumb)
            + usize::from(ser_del)
            + usize::from(ser_err);
        let mut state = serializer.serialize_struct("CustomUploaderItem", len)?;
        if ser_version {
            serialize_nullable_str(&mut state, "Version", &self.version, wire, FIELD_VERSION)?;
        }
        if ser_name {
            state.serialize_field("Name", &self.name)?;
        }
        if ser_dest {
            state.serialize_field("DestinationType", &self.destination_type)?;
        }
        state.serialize_field("RequestMethod", &self.request_method)?;
        if ser_req_url {
            serialize_nullable_str(&mut state, "RequestURL", &self.request_url, wire, FIELD_REQUEST_URL)?;
        }
        if ser_params {
            state.serialize_field("Parameters", &self.parameters)?;
        }
        if ser_headers {
            state.serialize_field("Headers", &self.headers)?;
        }
        if ser_body {
            state.serialize_field("Body", &self.body)?;
        }
        if ser_args {
            state.serialize_field("Arguments", &self.arguments)?;
        }
        if ser_file_form {
            state.serialize_field("FileFormName", &self.file_form_name)?;
        }
        if ser_data {
            state.serialize_field("Data", &self.data)?;
        }
        if ser_url {
            serialize_nullable_str(&mut state, "URL", &self.url, wire, FIELD_URL)?;
        }
        if ser_thumb {
            serialize_nullable_str(&mut state, "ThumbnailURL", &self.thumbnail_url, wire, FIELD_THUMBNAIL_URL)?;
        }
        if ser_del {
            serialize_nullable_str(&mut state, "DeletionURL", &self.deletion_url, wire, FIELD_DELETION_URL)?;
        }
        if ser_err {
            serialize_nullable_str(&mut state, "ErrorMessage", &self.error_message, wire, FIELD_ERROR_MESSAGE)?;
        }
        state.end()
    }
}

impl Default for CustomUploaderItem {
    fn default() -> Self {
        Self {
            version: String::new(),
            name: String::new(),
            destination_type: CustomUploaderDestinationType::None,
            request_method: HttpMethod::POST,
            request_url: String::new(),
            parameters: None,
            headers: None,
            body: CustomUploaderBody::None,
            arguments: None,
            file_form_name: String::new(),
            data: String::new(),
            url: String::new(),
            thumbnail_url: String::new(),
            deletion_url: String::new(),
            error_message: String::new(),
            wire_presence: WirePresence::default(),
        }
    }
}

/// The fields of a `.sxcu` file.
const FIELDS: [&str; 15] = [
    "Version", "Name", "DestinationType", "RequestMethod", "RequestURL", "Parameters", "Headers", "Body", "Arguments", "FileFormName", "Data", "URL",
    "ThumbnailURL", "DeletionURL", "ErrorMessage",
];

/// Json.NET finds a field whatever the case of its name (`requestUrl`), the exact name first.
fn name_fields_as_written(members: &mut serde_json::Map<String, serde_json::Value>) {
    for field in FIELDS {
        if members.contains_key(field) {
            continue;
        }
        if let Some(value) = members.keys().find(|k| k.eq_ignore_ascii_case(field)).cloned().and_then(|k| members.remove(&k)) {
            members.insert(field.into(), value);
        }
    }
}

/// What the request is for: the file name and the text input (the text, or the URL to shorten).
pub struct Input<'a> {
    pub file_name: &'a str,
    pub input: &'a str,
}

impl CustomUploaderItem {
    /// A new uploader (`Init`).
    pub fn new() -> Self {
        Self { version: sharex_core::settings::SHAREX_VERSION.into(), body: CustomUploaderBody::MultipartFormData, ..Default::default() }
    }

    /// The name, or the host of the request URL (`ToString`).
    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let host = url::host_name(&self.request_url);
        if host.is_empty() { "Name".into() } else { host }
    }

    /// The name of the uploader's `.sxcu` file. The name comes from the uploader, which may have been imported, so the
    /// characters a file name cannot hold are left out: a `/`, `\` or `..` must not put Export all's file in another
    /// folder.
    pub fn file_name(&self) -> String {
        let name = sharex_core::name_parser::sanitize_file_name(&self.display_name());
        format!("{}.sxcu", if name.is_empty() { "Name" } else { &name })
    }

    /// Reads a `.sxcu` file or text.
    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        let mut value: serde_json::Value = lenient_json::from_str(sharex_core::settings::strip_bom(text))?;
        if let Some(members) = value.as_object_mut() {
            name_fields_as_written(members);
        }
        let mut item: Self = serde_json::from_value(value)?;
        item.check_backward_compatibility()?;
        Ok(item)
    }

    /// `JsonHelpers.DeserializeFromFile`: an uploader read from a `.sxcu` file, in UTF-8 or the UTF-16 some text
    /// editors save.
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        Self::from_json(&sharex_core::files::read_text(path)?)
    }

    pub fn to_json(&self) -> String {
        let mut item = self.clone();
        // `.sxcu` export matches C#'s `DefaultValueHandling.Ignore` + `NullValueHandling.Ignore`:
        // omit unset/null/default fields even when loaded from `UploadersConfig.json`.
        item.wire_presence = WirePresence::default();
        // The name is left out when it is just the host (`ShouldSerializeName`).
        if item.name == url::host_name(&item.request_url) {
            item.name.clear();
        }
        if !matches!(item.body, CustomUploaderBody::MultipartFormData | CustomUploaderBody::FormURLEncoded) {
            item.arguments = None;
        }
        if item.body != CustomUploaderBody::MultipartFormData {
            item.file_form_name.clear();
        }
        if !matches!(item.body, CustomUploaderBody::JSON | CustomUploaderBody::XML) {
            item.data.clear();
        }
        serde_json::to_string_pretty(&item).unwrap_or_default()
    }

    fn parser(&self, input: &Input, interaction: &Arc<dyn Interaction>) -> Parser {
        Parser { file_name: input.file_name.into(), input: input.input.into(), interaction: interaction.clone(), ..Default::default() }
    }

    fn parse_map(&self, map: &Option<IndexMap<String, String>>, input: &Input, interaction: &Arc<dyn Interaction>) -> Result<Vec<(String, String)>, String> {
        let parser = Parser { use_name_parser: true, ..self.parser(input, interaction) };
        map.iter().flatten().map(|(k, v)| Ok((k.clone(), parser.parse(v)?))).collect()
    }

    /// `GetRequestURL`.
    pub fn request_url(&self, input: &Input, interaction: &Arc<dyn Interaction>) -> Result<String, String> {
        if self.request_url.is_empty() {
            return Err(tr(s::CustomUploaderItem_Request_URL_must_be_configured).into());
        }
        let parser = Parser { url_encode: true, ..self.parser(input, interaction) };
        let url = url::fix_prefix(&parser.parse(&self.request_url)?);
        Ok(url::with_query(&url, &self.parse_map(&self.parameters, input, interaction)?))
    }

    fn content_type(&self) -> Option<&'static str> {
        match self.body {
            CustomUploaderBody::MultipartFormData => Some("multipart/form-data"),
            CustomUploaderBody::FormURLEncoded => Some("application/x-www-form-urlencoded"),
            CustomUploaderBody::JSON => Some("application/json"),
            CustomUploaderBody::XML => Some("application/xml"),
            CustomUploaderBody::Binary => Some("application/octet-stream"),
            CustomUploaderBody::None => None,
        }
    }

    /// `GetData`: the JSON or XML body with `{input}` and `{filename}` encoded for it.
    fn body_data(&self, input: &Input) -> String {
        let mut parser = sharex_core::name_parser::NameParser::new(sharex_core::name_parser::NameParserType::Text);
        parser.allow_file_read = false;
        let encode = |v: &str| match self.body {
            CustomUploaderBody::JSON => url::json_encode(v),
            CustomUploaderBody::XML => url::xml_encode(v),
            _ => v.to_string(),
        };
        // One pass (`BatchReplace`): text put in for `{input}` is not searched again for `{filename}`.
        batch_replace_ignore_case(&parser.parse(&self.data), &[("{input}", &encode(input.input)), ("{filename}", &encode(input.file_name))])
    }

    /// Sends the request: the file (multipart or binary), the text (form fields, JSON, XML) or nothing.
    pub fn send(&self, job: &Job, input: &Input, file: Option<UploadData>, interaction: &Arc<dyn Interaction>, result: &mut UploadResult) -> Option<ResponseInfo> {
        let built = (|| -> Result<(String, Vec<(String, String)>, Body), String> {
            let url = self.request_url(input, interaction)?;
            let headers = self.parse_map(&self.headers, input, interaction)?;
            // The uploader's own Content-Type header is the body's type. Not for a multipart body, whose type names the
            // boundary between its parts.
            let own = headers.iter().find(|(k, v)| k.eq_ignore_ascii_case("content-type") && !v.is_empty()).map(|(_, v)| v.clone());
            let content_type = || own.clone().or_else(|| self.content_type().map(str::to_string));
            let body = match (self.body, &file) {
                // `CustomTextUploader`: a text goes in the arguments when there is no name to send it as a file under.
                (CustomUploaderBody::MultipartFormData, Some(_)) if self.file_form_name.is_empty() && !input.input.is_empty() => {
                    Body::Multipart(Multipart::new(self.parse_map(&self.arguments, input, interaction)?))
                }
                (CustomUploaderBody::MultipartFormData, Some(data)) => {
                    if self.file_form_name.is_empty() {
                        return Err(tr(s::CustomUploaderItem_File_form_name_must_be_configured).into());
                    }
                    Body::Multipart(Multipart::new(self.parse_map(&self.arguments, input, interaction)?).file(&self.file_form_name, input.file_name, data.clone()))
                }
                (CustomUploaderBody::MultipartFormData, None) => Body::Multipart(Multipart::new(self.parse_map(&self.arguments, input, interaction)?)),
                (CustomUploaderBody::Binary, Some(data)) => Body::Stream { data: data.clone(), content_type: Some(own.clone().unwrap_or_else(|| http::mime_type(input.file_name))) },
                (CustomUploaderBody::FormURLEncoded, _) => {
                    let args = self.parse_map(&self.arguments, input, interaction)?;
                    Body::Bytes(url::query_string(&args, false).into_bytes(), content_type())
                }
                (CustomUploaderBody::JSON | CustomUploaderBody::XML, _) => Body::Bytes(self.body_data(input).into_bytes(), content_type()),
                (CustomUploaderBody::None, _) => Body::None,
                (body, _) => return Err(tr(s::CustomUploader_Unsupported_request_format).replace("{0}", body.name())),
            };
            Ok((url, headers, body))
        })();
        match built {
            Ok((url, headers, body)) => http::request(job, &mut result.errors, self.request_method.method(), &url, &headers, body),
            Err(e) => {
                result.errors.push(e);
                None
            }
        }
    }

    /// `ParseResponse`: the URLs from the response, or the error message.
    pub fn parse_response(&self, result: &mut UploadResult, response: &ResponseInfo, input: &Input, is_shortened_url: bool, interaction: &Arc<dyn Interaction>) {
        result.set_response(response);
        result.response_info = Some(response.clone());
        let parser = Parser { file_name: input.file_name.into(), response: Some(response.clone()), url_encode: true, interaction: interaction.clone(), ..Default::default() };
        let parsed = (|| -> Result<(), String> {
            if response.is_success() {
                let url = if self.url.is_empty() { response.text.clone() } else { parser.parse(&self.url)? };
                if url.is_empty() && self.url.contains("{output:") {
                    result.is_url_expected = false;
                }
                if is_shortened_url {
                    result.shortened_url = url;
                } else {
                    result.url = url;
                }
                result.thumbnail_url = parser.parse(&self.thumbnail_url)?;
                result.deletion_url = parser.parse(&self.deletion_url)?;
                result.is_success = true;
            } else if !self.error_message.is_empty() {
                let message = parser.parse(&self.error_message)?;
                if !message.is_empty() {
                    result.errors.insert(0, message);
                }
            }
            Ok(())
        })();
        if let Err(e) = parsed {
            let host = url::host_name(&self.request_url);
            result.errors.insert(0, format!("{}\n\n{e}", tr(s::CustomUploaderItem_Unable_to_parse_response).replace("{0}", &host)));
        }
    }

    /// Rejects files older than 12.3.1 and migrates the `$...$` syntax of files up to 13.7.1
    /// (`CheckBackwardCompatibility`).
    pub fn check_backward_compatibility(&mut self) -> anyhow::Result<()> {
        if self.version.is_empty() || compare_version(&self.version, "12.3.1").is_le() {
            anyhow::bail!("{}: {}", tr(s::CustomUploaderItem_Unsupported_custom_uploader), self.display_name());
        }
        // Query parameters in the request URL move to `Parameters`.
        let query = url::parse_query(&self.request_url);
        if !query.is_empty() {
            let params = self.parameters.get_or_insert_with(IndexMap::new);
            for (k, v) in query {
                params.entry(k).or_insert(v);
            }
            self.request_url = url::remove_query(&self.request_url).to_string();
        }
        if compare_version(&self.version, "13.7.1").is_le() {
            self.request_url = migrate_old_syntax(&self.request_url);
            for map in [&mut self.parameters, &mut self.headers, &mut self.arguments].into_iter().flatten() {
                for v in map.values_mut() {
                    *v = migrate_old_syntax(v);
                }
            }
            self.data = replace_ignore_case(&replace_ignore_case(&self.data, "$input$", "{input}"), "$filename$", "{filename}");
            for f in [&mut self.url, &mut self.thumbnail_url, &mut self.deletion_url, &mut self.error_message] {
                *f = migrate_old_syntax(f);
            }
            self.version = sharex_core::settings::SHAREX_VERSION.into();
        }
        Ok(())
    }
}

/// `Regex.Replace(text, pattern, replacement)` with .NET's pattern and replacement syntax (`$1`, `${name}`, `$&`, ...),
/// as the URL regex replace of the upload settings runs it. An error for a pattern .NET or `fancy_regex` rejects.
pub fn dotnet_regex_replace(text: &str, pattern: &str, replacement: &str) -> Result<String, String> {
    dotnet_regex::DotNetRegex::new(pattern)?.replace_all(text, replacement)
}

/// `Replace(from, to, StringComparison.OrdinalIgnoreCase)` for the ASCII placeholders it is used with. ASCII
/// lowercasing keeps every byte where it was, so the positions found in the lowered text hold in `text` whatever
/// else the body holds (a full lowercase changes `İ`'s length, which made this skip the placeholders).
fn replace_ignore_case(text: &str, from: &str, to: &str) -> String {
    batch_replace_ignore_case(text, &[(from, to)])
}

/// `StringExtensions.BatchReplace` with ASCII case ignored: one pass from left to right, trying each key in order at
/// every position, so a replacement is never searched again.
fn batch_replace_ignore_case(text: &str, pairs: &[(&str, &str)]) -> String {
    let lower = text.to_ascii_lowercase();
    let keys: Vec<(String, &str)> = pairs.iter().filter(|(from, _)| !from.is_empty()).map(|(from, to)| (from.to_ascii_lowercase(), *to)).collect();
    let mut out = String::with_capacity(text.len());
    let (mut last, mut at) = (0, 0);
    while at < text.len() {
        if let Some((from, to)) = keys.iter().find(|(from, _)| lower[at..].starts_with(from.as_str())) {
            out.push_str(&text[last..at]);
            out.push_str(to);
            at += from.len();
            last = at;
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[last..]);
    out
}

/// `$name$` to `{name}`, with `{` and `}` escaped.
fn migrate_old_syntax(input: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        match c {
            '$' => {
                out.push(if start { '{' } else { '}' });
                start = !start;
            }
            '\\' => {
                chars.next();
            }
            '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_replaced_in_any_case_beside_any_text() {
        assert_eq!(replace_ignore_case("İstanbul {Input} {INPUT}", "{input}", "x"), "İstanbul x x");
        assert_eq!(replace_ignore_case("ß{input}ß", "{input}", "y"), "ßyß");
        assert_eq!(replace_ignore_case("none", "", "z"), "none");
        // One pass: text put in for one key is not replaced again by the next.
        assert_eq!(batch_replace_ignore_case("{input}/{FileName}", &[("{input}", "a {filename}"), ("{filename}", "f.txt")]), "a {filename}/f.txt");
    }

    #[test]
    fn numbers_booleans_and_null_are_read_as_text() {
        let item = CustomUploaderItem::from_json(
            r#"{"Version":"18.0.0","RequestURL":"https://h.com","Headers":{"n":5,"b":true,"z":null},"Arguments":{"f":1.5,"i":-3},"Data":7,"URL":false}"#,
        )
        .unwrap();
        let pairs = |map: &Option<IndexMap<String, String>>| map.iter().flatten().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        assert_eq!(pairs(&item.headers), "n=5 b=true z=");
        assert_eq!(pairs(&item.arguments), "f=1.5 i=-3");
        assert_eq!((item.data.as_str(), item.url.as_str()), ("7", "false"));
        assert!(CustomUploaderItem::from_json(r#"{"Version":"18.0.0","Data":{"a":1}}"#).is_err());
    }

    #[test]
    fn hand_written_files_are_read() {
        let item = CustomUploaderItem::from_json(
            "// my server\n{version: '18.0.0', 'requestUrl': 'https://h.com/up', body: 'formUrlEncoded', arguments: {z: '1', a: '2', M: '3'}, url: '{json:url}',}",
        )
        .unwrap();
        assert_eq!((item.request_url.as_str(), item.body, item.url.as_str()), ("https://h.com/up", CustomUploaderBody::FormURLEncoded, "{json:url}"));
        // The arguments keep their order and the case of their names.
        assert_eq!(item.arguments.unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["z", "a", "M"]);
        // The exact name wins.
        let both = CustomUploaderItem::from_json(r#"{"Version":"18.0.0","url":"a","URL":"b"}"#).unwrap();
        assert_eq!(both.url, "b");
    }

    #[test]
    fn the_file_name_stays_in_its_folder() {
        let named = |name: &str| CustomUploaderItem { name: name.into(), ..Default::default() };
        assert_eq!(named("Example").file_name(), "Example.sxcu");
        assert_eq!(named("../../evil").file_name(), "....evil.sxcu");
        assert_eq!(named(r"a\b:c").file_name(), "abc.sxcu");
        assert_eq!(named("/").file_name(), "Name.sxcu");
    }

    #[test]
    fn sxcu() {
        let text = r#"{
  "Version": "14.0.0",
  "Name": "Example",
  "DestinationType": "ImageUploader, FileUploader",
  "RequestMethod": "POST",
  "RequestURL": "https://example.com/upload?key=abc",
  "Body": "MultipartFormData",
  "FileFormName": "file",
  "URL": "{json:url}"
}"#;
        let item = CustomUploaderItem::from_json(text).unwrap();
        assert!(item.destination_type.contains(CustomUploaderDestinationType::FileUploader));
        assert_eq!(item.request_url, "https://example.com/upload");
        assert_eq!(item.parameters.as_ref().unwrap()["key"], "abc");
        let i: Arc<dyn Interaction> = Arc::new(NoInteraction);
        assert_eq!(item.request_url(&Input { file_name: "a.png", input: "" }, &i).unwrap(), "https://example.com/upload?key=abc");
        let back = CustomUploaderItem::from_json(&item.to_json()).unwrap();
        assert_eq!(back, item);
        let mut result = UploadResult::default();
        let response = ResponseInfo { status: 200, text: r#"{"url":"https://x/y.png"}"#.into(), ..Default::default() };
        item.parse_response(&mut result, &response, &Input { file_name: "a.png", input: "" }, false, &i);
        assert_eq!(result.url, "https://x/y.png");
        assert_eq!(result.response, r#"{"url":"https://x/y.png"}"#);

        // A failed status keeps the response info for the error report but no Response, as C#'s
        // SendRequestFileAsync gives null, so the task menu has no "Show response..." (#442).
        let mut failed = UploadResult::default();
        let response = ResponseInfo { status: 500, status_text: "Internal Server Error".into(), text: "Internal error".into(), ..Default::default() };
        item.parse_response(&mut failed, &response, &Input { file_name: "a.png", input: "" }, false, &i);
        assert!(!failed.is_success);
        assert_eq!(failed.response, "");
        assert_eq!(failed.response_info.as_ref().map(|r| r.text.as_str()), Some("Internal error"));
    }

    #[test]
    fn migration() {
        assert_eq!(migrate_old_syntax("$json:url$ {x}"), "{json:url} \\{x\\}");
        let old = r#"{"Version":"13.0.0","RequestURL":"https://a.com","URL":"$json:link$"}"#;
        assert_eq!(CustomUploaderItem::from_json(old).unwrap().url, "{json:link}");
        assert!(CustomUploaderItem::from_json(r#"{"RequestURL":"https://a.com"}"#).is_err());
    }

    #[test]
    fn null_fields_round_trip_on_config_save_in_csharp_order() {
        let original = r#"{
  "Version": "18.0.1",
  "Name": "Example",
  "DestinationType": "ImageUploader",
  "RequestMethod": "POST",
  "RequestURL": "https://example.invalid/upload",
  "Body": "MultipartFormData",
  "FileFormName": "file",
  "URL": "{json:url}",
  "ThumbnailURL": null,
  "DeletionURL": null,
  "ErrorMessage": null
}"#;
        let item: CustomUploaderItem = serde_json::from_str(original).unwrap();
        assert_eq!(item.thumbnail_url, "");
        assert_eq!(item.deletion_url, "");
        assert_eq!(item.error_message, "");

        // Saving for UploadersConfig.json preserves every null key in C#'s exact field order.
        let written = serde_json::to_string_pretty(&item).unwrap();
        assert_eq!(written, original);

        // Also check through UploadersConfig::save.
        let mut config = crate::UploadersConfig::default();
        config.custom_uploaders_list.push(item.clone());
        let path = sharex_test_support::temp_dir("uploaders-custom-nulls").join("UploadersConfig.json");
        config.save(&path, None).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let parsed: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let entry = &parsed["CustomUploadersList"][0];
        assert_eq!(entry["ThumbnailURL"], serde_json::Value::Null);
        assert_eq!(entry["DeletionURL"], serde_json::Value::Null);
        assert_eq!(entry["ErrorMessage"], serde_json::Value::Null);
        // Verify C# order in the saved text: URL -> ThumbnailURL -> DeletionURL -> ErrorMessage.
        let pos_url = saved.find("\"URL\": \"{json:url}\"").unwrap();
        let pos_thumb = saved.find("\"ThumbnailURL\": null").unwrap();
        let pos_del = saved.find("\"DeletionURL\": null").unwrap();
        let pos_err = saved.find("\"ErrorMessage\": null").unwrap();
        assert!(pos_url < pos_thumb && pos_thumb < pos_del && pos_del < pos_err);

        // Other C# properties without ShouldSerialize* (Version, RequestURL, URL, DestinationType,
        // Body) also preserve explicit null / empty / "None" values on save.
        let all_unset = r#"{
  "Version": null,
  "DestinationType": "None",
  "RequestMethod": "POST",
  "RequestURL": null,
  "Body": "None",
  "URL": "",
  "ThumbnailURL": null,
  "DeletionURL": null,
  "ErrorMessage": null
}"#;
        let unset_item: CustomUploaderItem = serde_json::from_str(all_unset).unwrap();
        assert_eq!(serde_json::to_string_pretty(&unset_item).unwrap(), all_unset);

        // Setting a previously-null field to a non-empty string serializes the new value.
        let mut edited = item;
        edited.thumbnail_url = "{json:thumb}".into();
        let edited_val = serde_json::to_value(&edited).unwrap();
        assert_eq!(edited_val["ThumbnailURL"], "{json:thumb}");
        assert_eq!(edited_val["DeletionURL"], serde_json::Value::Null);
        assert_eq!(edited_val["ErrorMessage"], serde_json::Value::Null);
    }

    #[test]
    fn sxcu_export_omits_null_and_default_fields() {
        let from_config = r#"{
  "Version": "18.0.1",
  "Name": "Example",
  "DestinationType": "ImageUploader",
  "RequestMethod": "POST",
  "RequestURL": "https://example.invalid/upload",
  "Body": "MultipartFormData",
  "FileFormName": "file",
  "URL": "{json:url}",
  "ThumbnailURL": null,
  "DeletionURL": null,
  "ErrorMessage": null
}"#;
        let item: CustomUploaderItem = serde_json::from_str(from_config).unwrap();
        let exported = item.to_json();
        let value: serde_json::Value = serde_json::from_str(&exported).unwrap();
        let obj = value.as_object().unwrap();
        assert!(!obj.contains_key("ThumbnailURL"));
        assert!(!obj.contains_key("DeletionURL"));
        assert!(!obj.contains_key("ErrorMessage"));
        assert_eq!(obj["URL"], "{json:url}");

        // Explicit "None" enums and empty strings are also omitted on .sxcu export, matching C#'s
        // `JsonHelpers.SerializeToFile(..., DefaultValueHandling.Ignore, NullValueHandling.Ignore)`.
        let all_unset = r#"{
  "Version": null,
  "DestinationType": "None",
  "RequestMethod": "POST",
  "RequestURL": null,
  "Body": "None",
  "URL": "",
  "ThumbnailURL": null,
  "DeletionURL": null,
  "ErrorMessage": null
}"#;
        let unset_item: CustomUploaderItem = serde_json::from_str(all_unset).unwrap();
        let unset_export: serde_json::Value = serde_json::from_str(&unset_item.to_json()).unwrap();
        let unset_obj = unset_export.as_object().unwrap();
        assert_eq!(unset_obj.len(), 1);
        assert_eq!(unset_obj["RequestMethod"], "POST");
    }

    #[test]
    fn missing_keys_stay_missing_on_save() {
        // Decision: keys that were absent in the input JSON stay absent on save rather than being
        // synthesized as `null`. Although C# `SettingsBase.Save` would write `null` for missing
        // keys on its next save, C# deserializes missing keys identically to `null`, and keeping
        // missing keys absent avoids churn on files that omit them (such as the
        // `UploadersConfig.accounts.json` round-trip fixtures) while still preserving every `null`
        // key already present in a real C# `UploadersConfig.json` (SC-01).
        let without_nulls = r#"{
  "Version": "18.0.0",
  "Name": "My text host",
  "DestinationType": "TextUploader",
  "RequestMethod": "POST",
  "RequestURL": "https://paste.example.invalid/api",
  "Body": "FormURLEncoded",
  "URL": "{json:url}"
}"#;
        let item: CustomUploaderItem = serde_json::from_str(without_nulls).unwrap();
        let written = serde_json::to_string_pretty(&item).unwrap();
        assert_eq!(written, without_nulls);
        let obj = serde_json::to_value(&item).unwrap();
        assert!(obj.get("ThumbnailURL").is_none());
        assert!(obj.get("DeletionURL").is_none());
        assert!(obj.get("ErrorMessage").is_none());
    }

    #[test]
    fn custom_uploader_item_debug_redacts_secrets() {
        let mut item = CustomUploaderItem::new();
        item.name = "My Uploader".into();
        item.request_url = "https://api.example.com/upload?api_key=SECRET_URL_KEY".into();
        item.headers = Some(IndexMap::from([("Authorization".into(), "Bearer SECRET_HDR".into())]));
        item.parameters = Some(IndexMap::from([("token".into(), "SECRET_PARAM".into())]));
        item.arguments = Some(IndexMap::from([("secret".into(), "SECRET_ARG".into())]));
        item.data = r#"{"password":"SECRET_BODY"}"#.into();
        item.url = "https://cdn.example.com/{json:id}?token=SECRET_RES_URL".into();
        item.thumbnail_url = "https://cdn.example.com/thumb?token=SECRET_THUMB_URL".into();
        item.deletion_url = "https://cdn.example.com/delete?secret=SECRET_DEL_URL".into();
        item.error_message = "key=SECRET_ERR_MSG".into();

        let dbg = format!("{item:?}");
        assert!(dbg.contains("My Uploader"), "{dbg}");
        assert!(dbg.contains("Authorization"), "{dbg}");
        for secret in [
            "SECRET_URL_KEY",
            "SECRET_HDR",
            "SECRET_PARAM",
            "SECRET_ARG",
            "SECRET_BODY",
            "SECRET_RES_URL",
            "SECRET_THUMB_URL",
            "SECRET_DEL_URL",
            "SECRET_ERR_MSG",
        ] {
            assert!(!dbg.contains(secret), "CustomUploaderItem Debug leaked {secret}: {dbg}");
        }
    }
}
