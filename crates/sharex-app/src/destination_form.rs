//! The Destination settings form as pure data: which members of an uploader instance's settings JSON become
//! form fields, which editor each one gets, and how one field's edit is written back. Logic only (issue #80,
//! slice 1); slice 2 renders these fields in a window.
//!
//! The rules come from the legacy Avalonia page builder,
//! `legacy/ShareX.UploadersLib/Presentation/DestinationSettings/DestinationSettingsPageBuilder.cs`: the
//! member's JSON type plays the part of the C# property type (`CreateEditor`), and the object key the part
//! of the member name (`IsSecret`, `IsAuthenticationMember`, `FormatLabel`). Members the form cannot edit
//! (objects, mixed arrays) are returned to the caller for its raw JSON editor, the way nested values go
//! into cards and list editors there.

pub use crate::destination_pages::Choices;
use crate::destination_pages::{self, Kind, Member};
use std::collections::HashSet;

/// Formats a settings member's name for display (`FormatLabel`): underscores become spaces, an acronym is
/// split from the word that follows it ("ACLPublic" -> "ACL Public"), a space goes before each uppercase
/// letter that follows a lowercase letter or digit ("SetPublic" -> "Set Public", "S3Endpoint" ->
/// "S3 Endpoint"), and the result is trimmed. If the uploaders catalog has a `DestinationSettings_Field_*`
/// string for the label (every run of non-alphanumeric characters replaced by `_`, like the legacy resource
/// name), that string is returned; otherwise the formatted label itself.
///
/// Legacy looks the name up in the UploadersLib `Localization.Strings` catalog (the `uploaders` catalog here) and
/// falls back to the formatted label the same way.
pub fn format_label(raw: &str) -> String {
    let formatted = split_words(raw);
    catalog_label(&formatted).map_or(formatted, str::to_string)
}

/// The member name with spaces between its words.
fn split_words(raw: &str) -> String {
    split_word_boundaries(&split_acronym_from_word(&raw.replace('_', " "))).trim().to_string()
}

/// The `DestinationSettings_Field_*` string of a formatted label, in the current language.
fn catalog_label(formatted: &str) -> Option<&'static str> {
    let name = format!("DestinationSettings_Field_{}", resource_name(formatted));
    sharex_l10n::tr_name(sharex_l10n::uploaders::CATALOG, &name)
}

/// Whether a settings member is a credential and must be edited in a password box (`IsSecret`, by name; the
/// legacy `JsonEncryptAttribute` has no JSON counterpart): the name contains `Password` or `Secret`, or
/// ends with `Token`, `APIKey` or `AccessKey`, or is one of the uploaders' own credential names
/// ([`sharex_uploaders::instance_secrets::SECRET_KEYS`], which the secret store seals), ignoring case.
/// `UserKey` and `Auth_token` are in that list too; the form never shows them ([`is_authentication_key`]).
pub fn is_secret_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    sharex_uploaders::instance_secrets::SECRET_KEYS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(name))
        || lower.contains("password")
        || lower.contains("secret")
        || lower.ends_with("token")
        || lower.ends_with("apikey")
        || lower.ends_with("accesskey")
}

/// Whether a settings member is an authentication field the settings page never shows (`IsAuthenticationMember`'s
/// name rules; the `OAuthUserInfo` type check has no JSON counterpart): the name contains `OAuth`, or equals
/// `Auth_token` or `UserKey`, ignoring case.
pub fn is_authentication_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("oauth") || lower == "auth_token" || lower == "userkey"
}

/// The editor a field renders (`CreateEditor`): bool is a check box, string a text box (a password box when
/// [`is_secret_key`]), a whole number or other number a number box, an enum choice a combo box, and a string list a
/// list editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// A plain string member, shown as a text box.
    Text,
    /// A string member named like a credential ([`is_secret_key`]), shown as a password box.
    Secret,
    /// A bool member, shown as a check box.
    Bool,
    /// A member holding a whole number, shown as a number box that stores an integer.
    Integer,
    /// A member holding a fractional number, shown as a number box that stores a float.
    Number,
    /// An enum member from the uploader's schema, shown as a combo box.
    Choice(&'static Choices),
    /// An array of strings, shown as a list editor.
    StringList,
}

/// One settings member to render as a form row.
#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    /// The member's name in the settings object, the key [`set_field`] writes back.
    pub key: String,
    /// The display label ([`format_label`] of the key).
    pub label: String,
    /// The editor kind chosen from the member's JSON type.
    pub kind: FieldKind,
    /// The member's current value.
    pub value: serde_json::Value,
    /// A tooltip description when the member has one; always `None` until descriptions are ported.
    pub description: Option<String>,
}

/// Whether a `null` member is a struct-valued setting the form has no editor for (`*UserInfo`,
/// `ImgurSelectedAlbum`): shown as an empty text box it would let a typed string replace
/// the struct, so the form leaves it out and the JSON view keeps it untouched.
fn is_struct_member(key: &str, value: &serde_json::Value) -> bool {
    value.is_null()
        && (key.ends_with("UserInfo") || key == "ImgurSelectedAlbum")
}

/// The editor kind for a member's JSON value (`CreateEditor`'s type checks): string, bool, integer, other
/// number and string-only array members become fields (a secret-named string becomes [`FieldKind::Secret`];
/// `null` is shown as an empty text box), and objects and mixed arrays return `None`: not a form field.
fn field_kind(key: &str, value: &serde_json::Value) -> Option<FieldKind> {
    match value {
        serde_json::Value::Null | serde_json::Value::String(_) => Some(if is_secret_key(key) {
            FieldKind::Secret
        } else {
            FieldKind::Text
        }),
        serde_json::Value::Bool(_) => Some(FieldKind::Bool),
        serde_json::Value::Number(n) => Some(if n.is_i64() || n.is_u64() {
            FieldKind::Integer
        } else {
            FieldKind::Number
        }),
        serde_json::Value::Array(items) => items
            .iter()
            .all(|item| item.is_string())
            .then_some(FieldKind::StringList),
        serde_json::Value::Object(_) => None,
    }
}

/// Turns a settings object into form fields the way the legacy Destination settings page builder does: the
/// object's simple members become fields ([`field_kind`]), authentication members ([`is_authentication_key`])
/// are skipped entirely, and members the form cannot edit (objects, mixed or non-string arrays) come back as
/// the second list, for the caller's raw JSON editor. Keys named in `order` come first, in that order (an
/// entry missing from the object is ignored); the rest follow in the object's own iteration order. A
/// non-object `settings` value yields two empty lists.
pub fn form_fields(settings: &serde_json::Value, order: &[&str]) -> (Vec<FormField>, Vec<String>) {
    let Some(obj) = settings.as_object() else {
        return (Vec::new(), Vec::new());
    };

    let mut visited: HashSet<&str> = HashSet::new();
    let mut entries: Vec<(&str, &serde_json::Value)> = Vec::with_capacity(obj.len());
    for &key in order {
        if let Some(value) = obj.get(key)
            && visited.insert(key)
        {
            entries.push((key, value));
        }
    }
    for (key, value) in obj {
        if visited.insert(key.as_str()) {
            entries.push((key.as_str(), value));
        }
    }

    let mut fields = Vec::with_capacity(entries.len());
    let mut unsupported = Vec::new();
    for (key, value) in entries {
        if is_authentication_key(key) || is_struct_member(key, value) {
            continue;
        }
        match field_kind(key, value) {
            Some(kind) => fields.push(FormField {
                key: key.to_string(),
                label: format_label(key),
                kind,
                // A null member is shown as an empty text box.
                value: if value.is_null() {
                    serde_json::Value::String(String::new())
                } else {
                    value.clone()
                },
                description: None,
            }),
            None => unsupported.push(key.to_string()),
        }
    }
    (fields, unsupported)
}

fn member_field_kind(member: &Member, value: &serde_json::Value) -> Option<FieldKind> {
    match member.kind {
        Kind::Choice(choices) => match value {
            serde_json::Value::String(_) | serde_json::Value::Null => Some(FieldKind::Choice(choices)),
            _ => field_kind(member.name, value),
        },
        _ => match field_kind(member.name, value) {
            Some(FieldKind::Text) if destination_pages::is_secret(member) => Some(FieldKind::Secret),
            other => other,
        },
    }
}

/// Schema-aware form builder for an instance of `uploader`: orders fields after the C# Destination settings page,
/// assigns [`FieldKind::Choice`] to enum members, expands nested settings structs (such as `CheveretoUploader` and
/// `GoogleDriveSelectedDrive`) into dotted-key fields, and preserves any extra JSON keys at the end.
pub fn form_fields_for_uploader(settings: &serde_json::Value, uploader: &str) -> (Vec<FormField>, Vec<String>) {
    let Some(obj) = settings.as_object() else {
        return (Vec::new(), Vec::new());
    };
    let (prefixes, schema) = destination_pages::uploader_form_schema(uploader);
    if schema.is_empty() {
        return form_fields(settings, &[]);
    }

    let mut visited: HashSet<&str> = HashSet::new();
    let mut fields = Vec::new();
    let mut unsupported = Vec::new();

    for member in schema {
        if !visited.insert(member.name) {
            continue;
        }
        if destination_pages::is_authentication(member) || is_authentication_key(member.name) {
            continue;
        }
        let Some(value) = obj.get(member.name) else {
            continue;
        };
        if is_struct_member(member.name, value) {
            continue;
        }
        match (member.kind, value) {
            (Kind::Object(children), serde_json::Value::Object(child_obj)) if !children.is_empty() => {
                let mut child_visited: HashSet<&str> = HashSet::new();
                for child in children {
                    if !child_visited.insert(child.name) {
                        continue;
                    }
                    if destination_pages::is_authentication(child) || is_authentication_key(child.name) {
                        continue;
                    }
                    let Some(child_val) = child_obj.get(child.name) else {
                        continue;
                    };
                    let dotted = format!("{}.{}", member.name, child.name);
                    match member_field_kind(child, child_val) {
                        Some(kind) => fields.push(FormField {
                            key: dotted,
                            label: format_label(child.name),
                            kind,
                            value: if child_val.is_null() {
                                serde_json::Value::String(String::new())
                            } else {
                                child_val.clone()
                            },
                            description: child.description.map(|key| sharex_l10n::tr(key).to_string()),
                        }),
                        None => unsupported.push(dotted),
                    }
                }
                for (ck, cv) in child_obj {
                    if !child_visited.insert(ck.as_str()) || is_authentication_key(ck) {
                        continue;
                    }
                    let dotted = format!("{}.{ck}", member.name);
                    match field_kind(ck, cv) {
                        Some(kind) => fields.push(FormField {
                            key: dotted,
                            label: format_label(ck),
                            kind,
                            value: if cv.is_null() {
                                serde_json::Value::String(String::new())
                            } else {
                                cv.clone()
                            },
                            description: None,
                        }),
                        None => unsupported.push(dotted),
                    }
                }
            }
            _ => match member_field_kind(member, value) {
                Some(kind) => {
                    let label = if prefixes.is_empty() {
                        format_label(member.name)
                    } else {
                        destination_pages::top_level_label(member.name, prefixes)
                    };
                    fields.push(FormField {
                        key: member.name.to_string(),
                        label,
                        kind,
                        value: if value.is_null() {
                            serde_json::Value::String(String::new())
                        } else {
                            value.clone()
                        },
                        description: member.description.map(|key| sharex_l10n::tr(key).to_string()),
                    });
                }
                None => unsupported.push(member.name.to_string()),
            },
        }
    }

    // Append any remaining keys present in settings that were not covered by the uploader schema.
    for (key, value) in obj {
        if !visited.insert(key.as_str()) {
            continue;
        }
        if is_authentication_key(key) || is_struct_member(key, value) {
            continue;
        }
        match field_kind(key, value) {
            Some(kind) => fields.push(FormField {
                key: key.to_string(),
                label: format_label(key),
                kind,
                value: if value.is_null() {
                    serde_json::Value::String(String::new())
                } else {
                    value.clone()
                },
                description: None,
            }),
            None => unsupported.push(key.to_string()),
        }
    }
    (fields, unsupported)
}

/// One field's edited value, as the form sends it back: typed text (or a password box's), a check box state,
/// a number box value, or a list editor's items.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldInput {
    /// Text typed into a text or password box.
    Text(String),
    /// A check box's on/off state.
    Bool(bool),
    /// A number box's value for a float member; an integer field only accepts a whole one within +-2^53.
    Number(f64),
    /// A whole number for an integer member, exact.
    Int(i64),
    /// A whole number above `i64::MAX` for an integer member that already held one, exact.
    UInt(u64),
    /// A string list's items.
    List(Vec<String>),
}

/// Writes one field edit back into the settings object (the `DestinationValue<T>` setter's part): only that
/// member is set and every other member is left untouched, and the member's JSON type is kept (an integer
/// field stores an integer, a number field a float, text and secret members a string, a string list an
/// array of strings). An unknown key, a non-object `settings` value or an input that does not fit the
/// member's type is an `Err` naming the key, and changes nothing. The sealed-credential marker
/// `<stored securely>` is an ordinary string here: a secret member holding it is written back like any
/// other text.
pub fn set_field(
    settings: &mut serde_json::Value,
    key: &str,
    input: FieldInput,
) -> Result<(), String> {
    if !settings.is_object() {
        return Err(format!("cannot set field {key}: settings is not an object"));
    }
    let mut segments = key.split('.').peekable();
    let mut cur = settings;
    let mut leaf_key = key;
    while let Some(seg) = segments.next() {
        if segments.peek().is_none() {
            leaf_key = seg;
            break;
        }
        let Some(next) = cur.as_object_mut().and_then(|m| m.get_mut(seg)) else {
            return Err(format!("unknown field {key}"));
        };
        cur = next;
    }
    let Some(obj) = cur.as_object_mut() else {
        return Err(format!("unknown field {key}"));
    };
    let Some(current) = obj.get(leaf_key) else {
        return Err(format!("unknown field {key}"));
    };

    let value = match input {
        FieldInput::Text(text) => match field_kind(leaf_key, current) {
            Some(FieldKind::Text | FieldKind::Secret) => serde_json::Value::String(text),
            _ => return Err(format!("type mismatch for field {key}: expected text")),
        },
        FieldInput::Bool(on) => match field_kind(leaf_key, current) {
            Some(FieldKind::Bool) => serde_json::Value::Bool(on),
            _ => {
                return Err(format!(
                    "type mismatch for field {key}: expected a check box value"
                ));
            }
        },
        FieldInput::Number(n) => match field_kind(leaf_key, current) {
            Some(FieldKind::Integer) => {
                // Beyond 2^53 an f64 no longer holds every whole number, so such input is refused, never rounded.
                if !n.is_finite() || n.fract() != 0.0 || n.abs() > 9_007_199_254_740_992.0 {
                    return Err(format!(
                        "type mismatch for field {key}: expected a whole number"
                    ));
                }
                serde_json::Value::Number(serde_json::Number::from(n as i64))
            }
            Some(FieldKind::Number) => {
                let Some(number) = serde_json::Number::from_f64(n) else {
                    return Err(format!(
                        "type mismatch for field {key}: expected a finite number"
                    ));
                };
                serde_json::Value::Number(number)
            }
            _ => return Err(format!("type mismatch for field {key}: expected a number")),
        },
        FieldInput::Int(n) => match field_kind(leaf_key, current) {
            Some(FieldKind::Integer) => serde_json::Value::Number(serde_json::Number::from(n)),
            _ => return Err(format!("type mismatch for field {key}: expected a number")),
        },
        FieldInput::UInt(n) => match field_kind(leaf_key, current) {
            Some(FieldKind::Integer) => serde_json::Value::Number(serde_json::Number::from(n)),
            _ => return Err(format!("type mismatch for field {key}: expected a number")),
        },
        FieldInput::List(items) => match field_kind(leaf_key, current) {
            Some(FieldKind::StringList) => {
                serde_json::Value::Array(items.into_iter().map(serde_json::Value::String).collect())
            }
            _ => {
                return Err(format!(
                    "type mismatch for field {key}: expected a string list"
                ));
            }
        },
    };

    obj.insert(leaf_key.to_string(), value);
    Ok(())
}

/// What a form control holds, as plain data the window reads out of its controls: the text of a text,
/// password or number box, a check box state, or the text of a list editor (one item per line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawInput {
    /// The text of a text, password or number box.
    Text(String),
    /// A check box state.
    Bool(bool),
    /// A list editor's text, one item per line.
    Lines(String),
}

/// The control content a field starts with: its value as the text, check state or lines its control shows.
/// A secret member shows its stored text as is (the sealed-credential marker included).
pub fn raw_input_of(field: &FormField) -> RawInput {
    match (&field.kind, &field.value) {
        (FieldKind::Bool, serde_json::Value::Bool(on)) => RawInput::Bool(*on),
        (FieldKind::Integer | FieldKind::Number, serde_json::Value::Number(n)) => {
            RawInput::Text(n.to_string())
        }
        (FieldKind::StringList, serde_json::Value::Array(items)) => RawInput::Lines(
            items
                .iter()
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (_, serde_json::Value::String(text)) => RawInput::Text(text.clone()),
        _ => RawInput::Text(String::new()),
    }
}

/// The items of a list editor's text: one per line, each trimmed, empty lines dropped.
pub fn lines_to_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Turns what the controls hold into the edits to write: only a field whose control differs from what it
/// started with ([`raw_input_of`]) produces an edit, so an untouched field (a sealed credential showing
/// its marker, a `null` member shown as an empty box, a list with blank items) is never rewritten. A number
/// box that does not hold a number (an integer box: a whole number that fits, parsed exactly, never through a
/// float) is an `Err` naming the field's label (never its text). `fields` and
/// `raw` are parallel; a length mismatch is an `Err`.
pub fn collect_edits(
    fields: &[FormField],
    raw: &[RawInput],
) -> Result<Vec<(String, FieldInput)>, String> {
    if fields.len() != raw.len() {
        return Err("The settings form is out of date. Reselect the instance.".to_string());
    }
    let mut edits = Vec::new();
    for (field, now) in fields.iter().zip(raw) {
        if *now == raw_input_of(field) {
            continue;
        }
        let input = match (field.kind, now) {
            (FieldKind::Bool, RawInput::Bool(on)) => FieldInput::Bool(*on),
            (FieldKind::Text | FieldKind::Secret | FieldKind::Choice(_), RawInput::Text(text)) => {
                FieldInput::Text(text.clone())
            }
            (FieldKind::Integer, RawInput::Text(text)) => {
                let text = text.trim();
                // A member that held a number above `i64::MAX` is a u64 member; every other is an i64 one.
                let was_u64 = field.value.as_u64().is_some() && field.value.as_i64().is_none();
                let parsed = if was_u64 {
                    text.parse::<u64>().ok().map(FieldInput::UInt)
                } else {
                    text.parse::<i64>().ok().map(FieldInput::Int)
                };
                match parsed {
                    Some(input) => input,
                    None => {
                        return Err(sharex_l10n::tr(sharex_l10n::main::DestinationRoutesWindow_MustBeWholeNumber).replace("{0}", &field.label));
                    }
                }
            }
            (FieldKind::Number, RawInput::Text(text)) => match text.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => FieldInput::Number(n),
                _ => return Err(sharex_l10n::tr(sharex_l10n::main::DestinationRoutesWindow_MustBeNumber).replace("{0}", &field.label)),
            },
            (FieldKind::StringList, RawInput::Lines(text)) => FieldInput::List(lines_to_list(text)),
            _ => {
                return Err(format!(
                    "The control of {} does not fit its type.",
                    field.label
                ));
            }
        };
        edits.push((field.key.clone(), input));
    }
    Ok(edits)
}

/// Whether any secret field's control differs from what it started with: a credential typed but not yet applied.
pub fn secret_edited(fields: &[FormField], raw: &[RawInput]) -> bool {
    fields
        .iter()
        .zip(raw)
        .any(|(field, now)| field.kind == FieldKind::Secret && *now != raw_input_of(field))
}

/// The settings object after the form's edits: a copy of `base` with each edit from [`collect_edits`]
/// written by [`set_field`]. `base` itself is not changed; members without an edit (including the ones the
/// form cannot show) keep their exact value.
pub fn apply_form(
    base: &serde_json::Value,
    fields: &[FormField],
    raw: &[RawInput],
) -> Result<serde_json::Value, String> {
    let mut next = base.clone();
    for (key, input) in collect_edits(fields, raw)? {
        set_field(&mut next, &key, input)?;
    }
    Ok(next)
}

/// `Regex.Replace(value, "([A-Z]+)([A-Z][a-z])", "$1 $2")` with plain char logic: a run of two or more
/// uppercase letters followed by a lowercase letter splits before its last uppercase letter, and matching
/// resumes after that lowercase letter.
fn split_acronym_from_word(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_uppercase() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_uppercase() {
            i += 1;
        }
        if i - start >= 2 && i < chars.len() && chars[i].is_ascii_lowercase() {
            out.extend(chars[start..i - 1].iter().copied());
            out.push(' ');
            out.push(chars[i - 1]);
            out.push(chars[i]);
            i += 1;
        } else {
            out.extend(chars[start..i].iter().copied());
        }
    }
    out
}

/// `Regex.Replace(result, "([a-z0-9])([A-Z])", "$1 $2")` with plain char logic: a space goes between a
/// lowercase letter or digit and the uppercase letter that follows it.
fn split_word_boundaries(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        out.push(c);
        if let Some(&next) = chars.get(i + 1)
            && (c.is_ascii_lowercase() || c.is_ascii_digit())
            && next.is_ascii_uppercase()
        {
            out.push(' ');
        }
    }
    out
}

/// `Regex.Replace(result, "[^A-Za-z0-9]+", "_")`: one underscore per run of characters that are not ASCII
/// letters or digits, building the `DestinationSettings_Field_*` resource name from a formatted label.
fn resource_name(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut underscore_pending = false;
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            underscore_pending = false;
        } else if !underscore_pending {
            out.push('_');
            underscore_pending = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_label_is_looked_up_in_the_uploaders_catalog() {
        // `DestinationSettings_Field_Access_Key_ID` is a legacy string in the UploadersLib catalog.
        let localized = sharex_l10n::tr_name(
            sharex_l10n::uploaders::CATALOG,
            "DestinationSettings_Field_Access_Key_ID",
        );
        assert!(
            localized.is_some(),
            "the legacy field label is not in the uploaders catalog"
        );
        assert_eq!(format_label("AccessKeyID"), localized.unwrap());
    }

    /// A label or a drop-down entry without a string of its own would show in English in every language.
    #[test]
    fn every_label_and_choice_of_the_destination_pages_has_a_string() {
        use destination_pages::{CATEGORIES, account_editors, is_authentication, page_members, page_skips, unprefixed};
        let mut names: Vec<&str> = Vec::new();
        let mut choices: Vec<&Choices> = Vec::new();
        for def in CATEGORIES.iter().flat_map(|c| c.pages) {
            for member in page_members(def).filter(|m| !is_authentication(m) && !page_skips(def.id, m.name)) {
                names.push(unprefixed(member.name, def.prefixes));
                let children: Vec<&Member> = match member.kind {
                    Kind::Object(children) => children.iter().filter(|c| !is_authentication(c)).collect(),
                    Kind::List(accounts) => account_editors(accounts, 0).iter().map(|e| e.member).collect(),
                    _ => Vec::new(),
                };
                names.extend(children.iter().map(|c| c.name));
                choices.extend(children.into_iter().chain([member]).filter_map(|m| if let Kind::Choice(c) = m.kind { Some(c) } else { None }));
            }
        }
        #[cfg(feature = "routes-ui")]
        names.extend(crate::destination_ftp_view::CARDS.iter().flat_map(|(_, rows)| rows.iter().map(|r| r.label)));
        #[cfg(feature = "routes-ui")]
        names.extend(crate::destination_s3_view::SETTINGS_CARD.iter().chain(crate::destination_s3_view::ADVANCED_CARD).map(|r| r.label));
        let missing: std::collections::BTreeSet<String> =
            names.into_iter().filter(|n| !n.is_empty()).map(split_words).filter(|label| catalog_label(label).is_none()).collect();
        assert!(missing.is_empty(), "no DestinationSettings_Field_* string: {missing:?}");
        for list in choices {
            for (value, _) in list.values {
                let name = format!("{}_{value}", list.type_name);
                assert!(sharex_l10n::tr_name(sharex_l10n::uploaders::CATALOG, &name).is_some(), "no {name} string");
            }
        }
    }

    #[test]
    fn format_label_splits_names_like_the_legacy_page_builder() {
        // None of these names has a `DestinationSettings_Field_*` entry in the uploaders catalog except where
        // the legacy string equals the formatted label, so each label is the formatted name.
        assert_eq!(format_label("AccessKeyID"), "Access Key ID");
        assert_eq!(format_label("SetPublicACL"), "Set Public ACL");
        assert_eq!(format_label("UseCustomCNAME"), "Use Custom CNAME");
        assert_eq!(format_label("ObjectPrefix"), "Object Prefix");
        assert_eq!(format_label("UsePathStyle"), "Use Path Style");
        assert_eq!(format_label("Auth_token"), "Auth token");
        assert_eq!(format_label("Bucket"), "Bucket");
        assert_eq!(format_label("S3Endpoint"), "S3 Endpoint");
        assert_eq!(format_label("Version2Url"), "Version2 Url");
    }

    #[test]
    fn format_label_splits_acronyms_and_trims() {
        // `([A-Z]+)([A-Z][a-z])`: the split sits before the last uppercase letter of the acronym.
        assert_eq!(format_label("ACLPublic"), "ACL Public");
        assert_eq!(format_label("APIKey"), "API Key");
        // Underscores become spaces and the result is trimmed.
        assert_eq!(format_label("_Object_Prefix_"), "Object Prefix");
    }

    #[test]
    fn secret_keys_are_detected_by_name() {
        for key in [
            "SecretAccessKey",
            "Password",
            "ApiToken",
            "UserAPIKey",
            "ClientAccessKey",
        ] {
            assert!(is_secret_key(key), "{key} should be secret");
        }
        for key in ["AccessKeyID", "Bucket", "Endpoint", "KeyPrefix"] {
            assert!(!is_secret_key(key), "{key} should not be secret");
        }
        // The checks ignore case.
        assert!(is_secret_key("PASSWORD"));
        assert!(is_secret_key("My_Secret_Value"));
    }

    #[test]
    fn authentication_keys_are_detected_by_name() {
        for key in [
            "OAuth2Info",
            "BoxOAuth2Info",
            "Auth_token",
            "AUTH_TOKEN",
            "UserKey",
            "userkey",
        ] {
            assert!(is_authentication_key(key), "{key} should be authentication");
        }
        for key in ["Token", "UserKeys", "Password", "Bucket", "MegaSessionID"] {
            assert!(
                !is_authentication_key(key),
                "{key} should not be authentication"
            );
        }
    }

    #[test]
    fn field_kinds_follow_the_json_type() {
        let settings = json!({
            "Name": "my bucket",
            "Password": "hunter2",
            "Enabled": true,
            "Count": 5,
            "Signed": -3,
            "Ratio": 2.5,
            "Precise": 2.0,
            "Tags": ["a", "b"],
            "Nothing": null,
        });
        let (fields, unsupported) = form_fields(&settings, &[]);
        assert!(unsupported.is_empty());
        assert_eq!(fields.len(), 9);

        let field = |key: &str| fields.iter().find(|f| f.key == key).unwrap();
        assert_eq!(field("Name").kind, FieldKind::Text);
        assert_eq!(field("Name").value, json!("my bucket"));
        assert_eq!(field("Password").kind, FieldKind::Secret);
        assert_eq!(field("Password").value, json!("hunter2"));
        assert_eq!(field("Enabled").kind, FieldKind::Bool);
        assert_eq!(field("Count").kind, FieldKind::Integer);
        assert_eq!(field("Signed").kind, FieldKind::Integer);
        assert_eq!(field("Ratio").kind, FieldKind::Number);
        // A float that happens to be whole is still a float member.
        assert_eq!(field("Precise").kind, FieldKind::Number);
        assert_eq!(field("Tags").kind, FieldKind::StringList);
        // A null member renders as an empty text box.
        assert_eq!(field("Nothing").kind, FieldKind::Text);
        assert_eq!(field("Nothing").value, json!(""));

        // Labels come from `format_label` and no description is filled in yet.
        assert_eq!(field("Password").label, "Password");
        assert_eq!(field("Nothing").label, "Nothing");
        assert!(fields.iter().all(|f| f.description.is_none()));
    }

    #[test]
    fn authentication_keys_are_skipped_and_structured_members_are_unsupported() {
        let settings = json!({
            "OAuth2Info": {"access_token": "abc"},
            "Auth_token": "abc",
            "Nested": {"x": 1},
            "Mixed": [1, "a"],
            "Numbers": [1, 2],
            "Empty": [],
            "Name": "plain",
        });
        let (fields, unsupported) = form_fields(&settings, &[]);

        let keys: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&"Empty"));
        assert!(keys.contains(&"Name"));
        assert_eq!(field_kind("Empty", &json!([])), Some(FieldKind::StringList));

        let mut unsupported_sorted = unsupported.clone();
        unsupported_sorted.sort();
        assert_eq!(
            unsupported_sorted,
            vec![
                "Mixed".to_string(),
                "Nested".to_string(),
                "Numbers".to_string()
            ]
        );
    }

    #[test]
    fn order_governs_the_fields_and_missing_keys_are_ignored() {
        let settings = json!({"B": "second", "A": "first", "C": "third"});
        let (fields, _) = form_fields(&settings, &["A", "Missing", "C"]);
        // `A` and `C` in `order`'s order, then the rest in the object's own order.
        let keys: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, vec!["A", "C", "B"]);
    }

    #[test]
    fn order_covers_fields_unsupported_and_auth_keys() {
        let settings = json!({
            "B": "second",
            "A": "first",
            "Nested": {"x": 1},
            "OAuth2Info": {"access_token": "t"},
            "Z": "last",
        });
        let (fields, unsupported) = form_fields(
            &settings,
            &["A", "Missing", "Nested", "OAuth2Info", "Z", "B"],
        );
        let keys: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, vec!["A", "Z", "B"]);
        assert_eq!(unsupported, vec!["Nested".to_string()]);
    }

    #[test]
    fn non_object_settings_yield_no_fields() {
        for settings in [json!(5), json!("text"), json!([1, 2]), json!(null)] {
            let (fields, unsupported) = form_fields(&settings, &["A"]);
            assert!(fields.is_empty());
            assert!(unsupported.is_empty());
        }
    }

    #[test]
    fn set_field_writes_each_type_and_keeps_the_member_type() {
        let mut settings = json!({
            "Name": "old",
            "Password": "<stored securely>",
            "Enabled": false,
            "Count": 5,
            "Ratio": 2.5,
            "Tags": ["a"],
            "Nothing": null,
        });

        set_field(&mut settings, "Name", FieldInput::Text("new".into())).unwrap();
        assert_eq!(settings["Name"], json!("new"));

        // The sealed-credential marker is an ordinary string.
        set_field(
            &mut settings,
            "Password",
            FieldInput::Text("real-secret".into()),
        )
        .unwrap();
        assert_eq!(settings["Password"], json!("real-secret"));

        set_field(&mut settings, "Enabled", FieldInput::Bool(true)).unwrap();
        assert_eq!(settings["Enabled"], json!(true));

        // Integer fields only accept whole numbers and store integers.
        set_field(&mut settings, "Count", FieldInput::Number(7.0)).unwrap();
        assert_eq!(settings["Count"], json!(7));
        assert!(settings["Count"].is_i64());

        set_field(&mut settings, "Ratio", FieldInput::Number(1.25)).unwrap();
        assert_eq!(settings["Ratio"], json!(1.25));

        set_field(
            &mut settings,
            "Tags",
            FieldInput::List(vec!["a".into(), "b".into()]),
        )
        .unwrap();
        assert_eq!(settings["Tags"], json!(["a", "b"]));

        // A null member renders as empty text, so writing it stores a string.
        set_field(&mut settings, "Nothing", FieldInput::Text("filled".into())).unwrap();
        assert_eq!(settings["Nothing"], json!("filled"));

        // Every member ends with exactly the value set above and nothing else changed.
        assert_eq!(
            settings,
            json!({
                "Name": "new",
                "Password": "real-secret",
                "Enabled": true,
                "Count": 7,
                "Ratio": 1.25,
                "Tags": ["a", "b"],
                "Nothing": "filled",
            })
        );
    }

    #[test]
    fn set_field_rejects_every_type_mismatch_and_changes_nothing() {
        let mut settings = json!({
            "Name": "old",
            "Enabled": true,
            "Count": 5,
            "Ratio": 2.5,
            "Tags": ["a"],
            "Nested": {"x": 1},
            "Mixed": [1, "a"],
        });
        let before = settings.clone();

        for (key, input) in [
            ("Name", FieldInput::Bool(true)),
            ("Name", FieldInput::Number(1.0)),
            ("Name", FieldInput::List(vec!["a".into()])),
            ("Enabled", FieldInput::Text("yes".into())),
            ("Enabled", FieldInput::Number(1.0)),
            ("Count", FieldInput::Text("5".into())),
            ("Count", FieldInput::Bool(true)),
            ("Count", FieldInput::Number(3.5)),
            ("Count", FieldInput::List(vec![])),
            ("Ratio", FieldInput::Text("2.5".into())),
            ("Ratio", FieldInput::Bool(false)),
            ("Tags", FieldInput::Text("a".into())),
            ("Tags", FieldInput::Number(1.0)),
            ("Nested", FieldInput::Text("x".into())),
            ("Nested", FieldInput::List(vec!["x".into()])),
            ("Mixed", FieldInput::List(vec!["x".into()])),
        ] {
            assert!(
                set_field(&mut settings, key, input).is_err(),
                "{key} should reject the input"
            );
            assert_eq!(settings, before, "{key} must not change on a rejected set");
        }
    }

    #[test]
    fn set_field_errors_name_the_key_and_not_the_value() {
        let mut settings = json!({"Count": 5});
        let err = set_field(&mut settings, "Count", FieldInput::Number(3.5)).unwrap_err();
        assert!(err.contains("Count"));
        assert!(!err.contains("3.5"));
        assert_eq!(settings, json!({"Count": 5}));

        let err = set_field(
            &mut settings,
            "Missing",
            FieldInput::Text("a secret value".into()),
        )
        .unwrap_err();
        assert!(err.contains("Missing"));
        assert!(!err.contains("a secret value"));
    }

    #[test]
    fn set_field_rejects_unknown_keys_and_non_object_settings() {
        let mut settings = json!({"Name": "old"});
        let err = set_field(&mut settings, "Missing", FieldInput::Text("x".into())).unwrap_err();
        assert!(err.contains("Missing"));
        assert_eq!(settings, json!({"Name": "old"}));

        let mut array = json!([1, 2]);
        assert!(set_field(&mut array, "Name", FieldInput::Text("x".into())).is_err());
        assert_eq!(array, json!([1, 2]));

        let mut number = json!(5);
        assert!(set_field(&mut number, "Name", FieldInput::Text("x".into())).is_err());
        assert_eq!(number, json!(5));
    }

    #[test]
    fn amazon_s3_settings_become_fields_in_order() {
        let settings = json!({
            "AccessKeyID": "AKIAIOSFODNN7EXAMPLE",
            "SecretAccessKey": "test-secret",
            "Endpoint": "s3.amazonaws.com",
            "Region": "us-east-1",
            "UsePathStyle": false,
            "Bucket": "my-bucket",
            "ObjectPrefix": "shots/",
            "UseCustomCNAME": false,
            "CustomDomain": "",
            "StorageClass": "Standard",
            "SetPublicACL": true,
            "SignedPayload": false,
            "RemoveExtensionImage": ["png", "jpg"],
            "RemoveExtensionVideo": ["mp4"],
            "RemoveExtensionText": ["txt"],
        });
        let order = [
            "AccessKeyID",
            "SecretAccessKey",
            "Endpoint",
            "Region",
            "UsePathStyle",
            "Bucket",
            "ObjectPrefix",
            "UseCustomCNAME",
            "CustomDomain",
            "StorageClass",
            "SetPublicACL",
            "SignedPayload",
            "RemoveExtensionImage",
            "RemoveExtensionVideo",
            "RemoveExtensionText",
        ];
        let (fields, unsupported) = form_fields(&settings, &order);
        assert!(unsupported.is_empty());

        // `order` names every member, so the field order is exactly it.
        let keys: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, order.to_vec());

        let kinds: Vec<(&str, FieldKind)> =
            fields.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            kinds,
            vec![
                ("AccessKeyID", FieldKind::Text),
                ("SecretAccessKey", FieldKind::Secret),
                ("Endpoint", FieldKind::Text),
                ("Region", FieldKind::Text),
                ("UsePathStyle", FieldKind::Bool),
                ("Bucket", FieldKind::Text),
                ("ObjectPrefix", FieldKind::Text),
                ("UseCustomCNAME", FieldKind::Bool),
                ("CustomDomain", FieldKind::Text),
                ("StorageClass", FieldKind::Text),
                ("SetPublicACL", FieldKind::Bool),
                ("SignedPayload", FieldKind::Bool),
                ("RemoveExtensionImage", FieldKind::StringList),
                ("RemoveExtensionVideo", FieldKind::StringList),
                ("RemoveExtensionText", FieldKind::StringList),
            ]
        );

        let field = |key: &str| fields.iter().find(|f| f.key == key).unwrap();
        assert_eq!(field("AccessKeyID").label, "Access Key ID");
        assert_eq!(field("SecretAccessKey").label, "Secret Access Key");
        assert_eq!(field("SecretAccessKey").value, json!("test-secret"));
        assert_eq!(field("UsePathStyle").label, "Use Path Style");
        assert_eq!(field("SetPublicACL").label, "Set Public ACL");
        assert_eq!(field("UseCustomCNAME").label, "Use Custom CNAME");
        assert_eq!(
            field("RemoveExtensionImage").label,
            "Remove Extension Image"
        );
        assert_eq!(field("RemoveExtensionImage").value, json!(["png", "jpg"]));

        // Without `order` the same members come back; only their order is the object's own, so compare
        // sorted key sets.
        let (unordered, unordered_unsupported) = form_fields(&settings, &[]);
        assert!(unordered_unsupported.is_empty());
        let mut unordered_keys: Vec<&str> = unordered.iter().map(|f| f.key.as_str()).collect();
        unordered_keys.sort_unstable();
        let mut order_sorted = order.to_vec();
        order_sorted.sort_unstable();
        assert_eq!(unordered_keys, order_sorted);

        // Edits write back member by member and leave every other member alone.
        let mut edited = settings.clone();
        set_field(
            &mut edited,
            "SecretAccessKey",
            FieldInput::Text("new-secret".into()),
        )
        .unwrap();
        assert_eq!(edited["SecretAccessKey"], json!("new-secret"));
        set_field(&mut edited, "UsePathStyle", FieldInput::Bool(true)).unwrap();
        assert_eq!(edited["UsePathStyle"], json!(true));
        set_field(
            &mut edited,
            "RemoveExtensionVideo",
            FieldInput::List(vec!["mp4".into(), "webm".into()]),
        )
        .unwrap();
        assert_eq!(edited["RemoveExtensionVideo"], json!(["mp4", "webm"]));
        assert_eq!(edited["Bucket"], json!("my-bucket"));
        assert_eq!(edited["SetPublicACL"], json!(true));
        assert_eq!(edited["RemoveExtensionImage"], json!(["png", "jpg"]));
    }

    fn sample() -> serde_json::Value {
        serde_json::json!({
            "Bucket": "media",
            "SecretAccessKey": "<stored securely>",
            "UseHttps": true,
            "Port": 443,
            "Scale": 1.5,
            "Tags": ["a", "b"],
            "Note": null,
            "Extra": { "x": 1 }
        })
    }

    fn raw_of_all(fields: &[FormField]) -> Vec<RawInput> {
        fields.iter().map(raw_input_of).collect()
    }

    #[test]
    fn untouched_form_leaves_settings_identical() {
        let base = sample();
        let (fields, _) = form_fields(&base, &[]);
        let next = apply_form(&base, &fields, &raw_of_all(&fields)).unwrap();
        assert_eq!(next, base);
    }

    #[test]
    fn untouched_secret_keeps_the_marker_and_changed_one_changes_only_its_key() {
        let base = sample();
        let (fields, _) = form_fields(&base, &[]);
        let mut raw = raw_of_all(&fields);
        let pos = fields.iter().position(|f| f.key == "Bucket").unwrap();
        raw[pos] = RawInput::Text("other".into());
        let next = apply_form(&base, &fields, &raw).unwrap();
        assert_eq!(next["SecretAccessKey"], base["SecretAccessKey"]);
        assert_eq!(next["Bucket"], "other");

        let spos = fields
            .iter()
            .position(|f| f.key == "SecretAccessKey")
            .unwrap();
        let mut raw = raw_of_all(&fields);
        raw[spos] = RawInput::Text("new-value".into());
        let next = apply_form(&base, &fields, &raw).unwrap();
        let mut expected = base.clone();
        expected["SecretAccessKey"] = "new-value".into();
        assert_eq!(next, expected);
    }

    #[test]
    fn emptied_secret_is_cleared() {
        let base = sample();
        let (fields, _) = form_fields(&base, &[]);
        let spos = fields
            .iter()
            .position(|f| f.key == "SecretAccessKey")
            .unwrap();
        let mut raw = raw_of_all(&fields);
        raw[spos] = RawInput::Text(String::new());
        let next = apply_form(&base, &fields, &raw).unwrap();
        assert_eq!(next["SecretAccessKey"], "");
    }

    #[test]
    fn edits_keep_member_types_and_unshown_members() {
        let base = sample();
        let (fields, unsupported) = form_fields(&base, &[]);
        assert_eq!(unsupported, vec!["Extra".to_string()]);
        let mut raw = raw_of_all(&fields);
        for (field, slot) in fields.iter().zip(raw.iter_mut()) {
            match field.key.as_str() {
                "UseHttps" => *slot = RawInput::Bool(false),
                "Port" => *slot = RawInput::Text(" 8080 ".into()),
                "Scale" => *slot = RawInput::Text("2.5".into()),
                "Tags" => *slot = RawInput::Lines("x\n\n  y  \n".into()),
                "Note" => *slot = RawInput::Text("hello".into()),
                _ => {}
            }
        }
        let next = apply_form(&base, &fields, &raw).unwrap();
        assert_eq!(next["UseHttps"], false);
        assert_eq!(next["Port"], 8080);
        assert!(next["Port"].is_i64() || next["Port"].is_u64());
        assert_eq!(next["Scale"], 2.5);
        assert_eq!(next["Tags"], serde_json::json!(["x", "y"]));
        assert_eq!(next["Note"], "hello");
        assert_eq!(next["Extra"], base["Extra"]);
    }

    #[test]
    fn bad_number_names_the_label_and_not_the_text() {
        let base = sample();
        let (fields, _) = form_fields(&base, &[]);
        let pos = fields.iter().position(|f| f.key == "Port").unwrap();
        let mut raw = raw_of_all(&fields);
        raw[pos] = RawInput::Text("12abc".into());
        let err = apply_form(&base, &fields, &raw).unwrap_err();
        assert!(err.contains("Port") && !err.contains("12abc"));
        raw[pos] = RawInput::Text("1.5".into());
        assert!(apply_form(&base, &fields, &raw).is_err());
    }

    #[test]
    fn every_sealed_credential_name_is_a_secret_field() {
        for key in sharex_uploaders::instance_secrets::SECRET_KEYS {
            assert!(is_secret_key(key), "{key} should be secret");
            if is_authentication_key(key) {
                continue; // never shown in the form
            }
            for value in [json!("x"), json!(null)] {
                assert_eq!(field_kind(key, &value), Some(FieldKind::Secret), "{key}");
            }
            let (fields, _) = form_fields(&json!({ *key: "v" }), &[]);
            assert_eq!(fields[0].kind, FieldKind::Secret, "{key}");
        }
        for key in [
            "B2ApplicationKey",
            "VgymeUserKey",
            "MegaSessionID",
            "MegaMasterKey",
            "YourlsSignature",
        ] {
            assert!(is_secret_key(key));
        }
    }

    #[test]
    fn null_secret_is_a_secret_and_untouched_secrets_make_no_edit() {
        let base = json!({"SecretAccessKey": null, "Password": "<stored securely>", "Bucket": "b"});
        let (fields, _) = form_fields(&base, &[]);
        let kind = |k: &str| fields.iter().find(|f| f.key == k).unwrap().kind;
        assert_eq!(kind("SecretAccessKey"), FieldKind::Secret);
        assert_eq!(kind("Password"), FieldKind::Secret);
        assert!(
            collect_edits(&fields, &raw_of_all(&fields))
                .unwrap()
                .is_empty()
        );
        // A secret retyped as the marker text is restored, not an edit.
        let mut raw = raw_of_all(&fields);
        let pos = fields.iter().position(|f| f.key == "Password").unwrap();
        raw[pos] = RawInput::Text("changed".into());
        assert_eq!(collect_edits(&fields, &raw).unwrap().len(), 1);
        raw[pos] = RawInput::Text("<stored securely>".into());
        assert!(collect_edits(&fields, &raw).unwrap().is_empty());
        // Typing into the null secret is an edit.
        let npos = fields
            .iter()
            .position(|f| f.key == "SecretAccessKey")
            .unwrap();
        raw[npos] = RawInput::Text("k".into());
        assert_eq!(collect_edits(&fields, &raw).unwrap().len(), 1);
    }

    #[test]
    fn integers_are_exact_or_rejected() {
        let base = json!({"Port": 1, "Big": 18446744073709551615u64});
        let (fields, _) = form_fields(&base, &[]);
        let pos = fields.iter().position(|f| f.key == "Port").unwrap();
        let bpos = fields.iter().position(|f| f.key == "Big").unwrap();
        let apply = |slot: usize, text: &str| {
            let mut raw = raw_of_all(&fields);
            raw[slot] = RawInput::Text(text.into());
            apply_form(&base, &fields, &raw)
        };
        for bad in [
            "99999999999999999999",
            "1.5",
            "1e3",
            "abc",
            "NaN",
            "inf",
            "",
        ] {
            let err = apply(pos, bad).unwrap_err();
            assert!(
                err.contains("Port") && !err.contains(bad.trim()) || bad.is_empty(),
                "{bad}: {err}"
            );
        }
        assert_eq!(
            apply(pos, "9007199254740993").unwrap()["Port"].as_i64(),
            Some(9007199254740993)
        );
        assert_eq!(apply(pos, "-42").unwrap()["Port"].as_i64(), Some(-42));
        assert_eq!(
            apply(pos, "9223372036854775807").unwrap()["Port"].as_i64(),
            Some(i64::MAX)
        );
        assert!(apply(pos, "9223372036854775808").is_err());
        assert_eq!(
            apply(bpos, "18446744073709551614").unwrap()["Big"].as_u64(),
            Some(u64::MAX - 1)
        );
        assert!(apply(bpos, "-1").is_err());
        // Floats stay floats and reject non-finite input.
        let fbase = json!({"Ratio": 2.5});
        let (ff, _) = form_fields(&fbase, &[]);
        for bad in ["NaN", "inf", "1e999"] {
            assert!(
                apply_form(&fbase, &ff, &[RawInput::Text(bad.into())]).is_err(),
                "{bad}"
            );
        }
        let n = apply_form(&fbase, &ff, &[RawInput::Text("3".into())]).unwrap();
        assert!(n["Ratio"].is_f64());
        // The f64 path of `set_field` refuses what a float cannot hold exactly.
        let mut s = json!({"Port": 1});
        assert!(set_field(&mut s, "Port", FieldInput::Number(1e19)).is_err());
        assert!(set_field(&mut s, "Port", FieldInput::Number(f64::NAN)).is_err());
        assert_eq!(s, json!({"Port": 1}));
    }

    #[test]
    fn touched_secret_fields_are_reported() {
        let base = json!({"Password": "<stored securely>", "Bucket": "b"});
        let (fields, _) = form_fields(&base, &[]);
        let mut raw = raw_of_all(&fields);
        assert!(!secret_edited(&fields, &raw));
        let b = fields.iter().position(|f| f.key == "Bucket").unwrap();
        raw[b] = RawInput::Text("c".into());
        assert!(!secret_edited(&fields, &raw));
        let p = fields.iter().position(|f| f.key == "Password").unwrap();
        raw[p] = RawInput::Text("typed".into());
        assert!(secret_edited(&fields, &raw));
    }

    #[test]
    fn null_struct_members_are_hidden_but_other_nulls_stay() {
        let base = json!({
            "GoogleDriveUserInfo": null,
            "ImgurSelectedAlbum": null,
            "Note": null,
            "Bucket": "b",
        });
        let (fields, unsupported) = form_fields(&base, &[]);
        let mut keys: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["Bucket", "Note"]);
        assert!(unsupported.is_empty());
        // Nothing the form does can touch the hidden members.
        let next = apply_form(&base, &fields, &raw_of_all(&fields)).unwrap();
        assert_eq!(next, base);
        // A non-null struct value is an object, so it is "not shown" as before.
        let (_, unsupported) = form_fields(&json!({"GoogleDriveUserInfo": {"a": 1}}), &[]);
        assert_eq!(unsupported, vec!["GoogleDriveUserInfo".to_string()]);
    }

    #[test]
    fn json_text_round_trip_rebuilds_the_same_fields() {
        let base = sample();
        let text = serde_json::to_string_pretty(&base).unwrap();
        let reread: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(form_fields(&reread, &[]), form_fields(&base, &[]));
    }

    #[test]
    fn raw_length_mismatch_is_an_error() {
        let base = sample();
        let (fields, _) = form_fields(&base, &[]);
        assert!(apply_form(&base, &fields, &[]).is_err());
    }

    #[test]
    fn uploader_schema_assigns_choice_combos_and_round_trips_edits() {
        let cfg = sharex_uploaders::UploadersConfig::default();
        let base = sharex_uploaders::instances::snapshot_settings_from_config("Imgur", &cfg);
        let (fields, unsupported) = form_fields_for_uploader(&base, "Imgur");
        assert!(unsupported.is_empty(), "{unsupported:?}");
        let acct = fields.iter().find(|f| f.key == "ImgurAccountType").expect("ImgurAccountType");
        assert!(matches!(acct.kind, FieldKind::Choice(c) if c.type_name == "AccountType"));
        assert_eq!(acct.label, "Account Type");
        let thumb = fields.iter().find(|f| f.key == "ImgurThumbnailType").expect("ImgurThumbnailType");
        assert!(matches!(thumb.kind, FieldKind::Choice(c) if c.type_name == "ImgurThumbnailType"));
        assert!(!fields.iter().any(|f| f.key == "ImgurOAuth2Info"));

        // Untouched form leaves settings identical.
        let mut raw = raw_of_all(&fields);
        assert_eq!(apply_form(&base, &fields, &raw).unwrap(), base);

        // Selecting a new enum choice updates only that key.
        let idx = fields.iter().position(|f| f.key == "ImgurAccountType").unwrap();
        raw[idx] = RawInput::Text("User".into());
        let updated = apply_form(&base, &fields, &raw).unwrap();
        assert_eq!(updated["ImgurAccountType"], json!("User"));
        assert_eq!(updated["ImgurThumbnailType"], base["ImgurThumbnailType"]);
    }

    #[test]
    fn pastebin_and_privatebin_whole_struct_uploaders_expose_choices_and_secrets() {
        let cfg = sharex_uploaders::UploadersConfig::default();
        for (uploader, choice_key, secret_key) in [
            ("Pastebin", "Exposure", "Password"),
            ("PrivateBin", "Format", "PastePassword"),
        ] {
            let base = sharex_uploaders::instances::snapshot_settings_from_config(uploader, &cfg);
            let (fields, unsupported) = form_fields_for_uploader(&base, uploader);
            assert!(unsupported.is_empty(), "{uploader}: {unsupported:?}");
            let choice = fields.iter().find(|f| f.key == choice_key).unwrap_or_else(|| panic!("{uploader}: missing {choice_key}"));
            assert!(matches!(choice.kind, FieldKind::Choice(_)), "{uploader}.{choice_key}: {:?}", choice.kind);
            let secret = fields.iter().find(|f| f.key == secret_key).unwrap_or_else(|| panic!("{uploader}: missing expected secret field"));
            assert_eq!(secret.kind, FieldKind::Secret, "{uploader}: expected FieldKind::Secret");
        }
    }

    #[test]
    fn nested_struct_fields_round_trip_and_preserve_sealed_secrets() {
        use sharex_uploaders::instance_secrets::{
            SEALED_MARKER, has_inline_secrets, load_instance_secrets, seal_instance,
        };
        use sharex_uploaders::instances::{DestinationInstance, PremadeFileType};
        use sharex_uploaders::oauth::MemorySecretStore;

        let store = MemorySecretStore::new();
        let mut inst = DestinationInstance {
            id: "chev-1".into(),
            name: "My Chevereto".into(),
            uploader: "Chevereto".into(),
            accepts: vec![PremadeFileType::Images],
            settings: json!({
                "CheveretoUploader": {
                    "UploadURL": "https://img.example.com/api/1/upload",
                    "APIKey": "super-secret-api-key"
                },
                "CheveretoDirectURL": true
            }),
            secret_ref: None,
        };
        seal_instance(&store, &mut inst, None).unwrap();
        assert!(!has_inline_secrets(&inst.settings));
        assert_eq!(inst.settings["CheveretoUploader"]["APIKey"], json!(SEALED_MARKER));

        // Form exposes nested CheveretoUploader fields with APIKey masked as Secret.
        let (fields, unsupported) = form_fields_for_uploader(&inst.settings, "Chevereto");
        assert!(unsupported.is_empty(), "{unsupported:?}");
        let url_idx = fields.iter().position(|f| f.key == "CheveretoUploader.UploadURL").unwrap();
        let key_idx = fields.iter().position(|f| f.key == "CheveretoUploader.APIKey").unwrap();
        let direct_idx = fields.iter().position(|f| f.key == "CheveretoDirectURL").unwrap();
        assert_eq!(fields[key_idx].kind, FieldKind::Secret);

        // Edit only UploadURL and DirectURL; leave sealed APIKey untouched.
        let mut raw = raw_of_all(&fields);
        assert!(!secret_edited(&fields, &raw));
        raw[url_idx] = RawInput::Text("https://new.example.com/api/1/upload".into());
        raw[direct_idx] = RawInput::Bool(false);
        assert!(!secret_edited(&fields, &raw));

        inst.settings = apply_form(&inst.settings, &fields, &raw).unwrap();
        seal_instance(&store, &mut inst, None).unwrap();
        assert!(!has_inline_secrets(&inst.settings));
        assert_eq!(inst.settings["CheveretoUploader"]["UploadURL"], json!("https://new.example.com/api/1/upload"));
        assert_eq!(inst.settings["CheveretoUploader"]["APIKey"], json!(SEALED_MARKER));
        assert_eq!(inst.settings["CheveretoDirectURL"], json!(false));

        // Stored secret is still intact in the secret store.
        let stored = load_instance_secrets(&store, inst.secret_ref.as_deref()).unwrap();
        assert_eq!(stored.get("CheveretoUploader.APIKey").map(String::as_str), Some("super-secret-api-key"));

        // Now replace the secret through the form and verify re-sealing updates the store without leaking to JSON.
        let (fields2, _) = form_fields_for_uploader(&inst.settings, "Chevereto");
        let mut raw2 = raw_of_all(&fields2);
        let key_idx2 = fields2.iter().position(|f| f.key == "CheveretoUploader.APIKey").unwrap();
        raw2[key_idx2] = RawInput::Text("rotated-secret-key".into());
        assert!(secret_edited(&fields2, &raw2));
        inst.settings = apply_form(&inst.settings, &fields2, &raw2).unwrap();
        seal_instance(&store, &mut inst, None).unwrap();
        assert!(!has_inline_secrets(&inst.settings));
        assert_eq!(inst.settings["CheveretoUploader"]["APIKey"], json!(SEALED_MARKER));
        let stored2 = load_instance_secrets(&store, inst.secret_ref.as_deref()).unwrap();
        assert_eq!(stored2.get("CheveretoUploader.APIKey").map(String::as_str), Some("rotated-secret-key"));
    }

    #[test]
    fn flickr_form_skips_oauth_info_and_keeps_it_untouched() {
        let cfg = sharex_uploaders::UploadersConfig::default();
        let mut base = sharex_uploaders::instances::snapshot_settings_from_config("Flickr", &cfg);
        base["FlickrOAuthInfo"] = json!({ "ConsumerKey": "ck-123" });
        let (fields, unsupported) = form_fields_for_uploader(&base, "Flickr");
        assert!(unsupported.is_empty(), "{unsupported:?}");
        assert!(!fields.iter().any(|f| f.key.contains("OAuth")));
        let direct = fields.iter().position(|f| f.key == "DirectLink").expect("DirectLink");
        let title = fields.iter().position(|f| f.key == "Title").expect("Title");
        assert!(fields[title].description.is_some());

        let mut raw = raw_of_all(&fields);
        raw[direct] = RawInput::Bool(!base["DirectLink"].as_bool().unwrap_or(false));
        raw[title] = RawInput::Text("Holiday".into());
        let updated = apply_form(&base, &fields, &raw).unwrap();
        assert_eq!(updated["Title"], json!("Holiday"));
        assert_eq!(updated["FlickrOAuthInfo"], json!({ "ConsumerKey": "ck-123" }));
    }

    #[test]
    fn custom_uploader_falls_back_to_generic_form_with_json_fallback_note() {
        let base = json!({
            "Name": "My Host",
            "RequestURL": "https://host.example/upload",
            "Headers": { "X-Test": "1" }
        });
        let (fields, unsupported) = form_fields_for_uploader(&base, "CustomUploader");
        assert!(fields.iter().any(|f| f.key == "Name"));
        assert!(fields.iter().any(|f| f.key == "RequestURL"));
        assert_eq!(unsupported, vec!["Headers".to_string()]);
    }
}
