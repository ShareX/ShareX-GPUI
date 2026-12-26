//! JSON as Json.NET reads it in the C# app. A reply written by hand in a server's script is often not strict JSON:
//! `{'url': 'https://…'}`, `{url: "…",}`, a comment, or a line break inside a string.

use serde_json::{Map, Number, Value};

/// `JsonTextReader`'s default `MaxDepth`.
const MAX_DEPTH: usize = 64;

/// `text` as a `T`, read strictly first. The error is the strict reader's, for text that Json.NET refuses too.
pub fn from_str<T: serde::de::DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(text).or_else(|e| match parse_lenient(text) {
        Some(value) => serde_json::from_value(value),
        None => Err(e),
    })
}

fn parse_lenient(text: &str) -> Option<Value> {
    let mut reader = Reader { rest: text };
    let value = reader.value(0)?;
    reader.skip_blank()?;
    reader.rest.is_empty().then_some(value)
}

struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest.strip_prefix(token).map(|rest| self.rest = rest).is_some()
    }

    /// Skips white space and comments; `None` for a comment without an end.
    fn skip_blank(&mut self) -> Option<()> {
        loop {
            self.rest = self.rest.trim_start_matches(|c: char| c.is_whitespace());
            if self.eat("/*") {
                self.rest = &self.rest[self.rest.find("*/")? + 2..];
            } else if self.eat("//") {
                self.rest = &self.rest[self.rest.find(['\r', '\n']).unwrap_or(self.rest.len())..];
            } else {
                return Some(());
            }
        }
    }

    /// The characters `is_part` takes from here on.
    fn take_while(&mut self, is_part: impl Fn(char) -> bool) -> &'a str {
        let (taken, rest) = self.rest.split_at(self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len()));
        self.rest = rest;
        taken
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        self.skip_blank()?;
        match self.rest.chars().next()? {
            '{' | '[' if depth == MAX_DEPTH => None,
            '{' => self.object(depth + 1),
            '[' => self.array(depth + 1),
            '"' | '\'' => self.string().map(Value::String),
            _ => self.literal(),
        }
    }

    fn object(&mut self, depth: usize) -> Option<Value> {
        self.eat("{");
        let mut members = Map::new();
        loop {
            self.skip_blank()?;
            if self.eat("}") {
                return Some(Value::Object(members));
            }
            let name = if self.rest.starts_with(['"', '\'']) {
                self.string()?
            } else {
                let name = self.take_while(|c| c.is_alphanumeric() || c == '_' || c == '$');
                if name.is_empty() {
                    return None;
                }
                name.to_string()
            };
            self.skip_blank()?;
            if !self.eat(":") {
                return None;
            }
            members.insert(name, self.value(depth)?);
            self.skip_blank()?;
            // A comma may follow the last member.
            if !self.eat(",") && !self.rest.starts_with('}') {
                return None;
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Value> {
        self.eat("[");
        let mut items = Vec::new();
        loop {
            self.skip_blank()?;
            if self.eat("]") {
                return Some(Value::Array(items));
            }
            // Nothing between two commas is an item without a value.
            items.push(if self.rest.starts_with(',') { Value::Null } else { self.value(depth)? });
            self.skip_blank()?;
            if !self.eat(",") && !self.rest.starts_with(']') {
                return None;
            }
        }
    }

    /// A string in either kind of quotes, which may hold line breaks and other control characters.
    fn string(&mut self) -> Option<String> {
        let mut chars = self.rest.chars();
        let quote = chars.next()?;
        let mut units: Vec<u16> = Vec::new();
        loop {
            let c = chars.next()?;
            if c == quote {
                self.rest = chars.as_str();
                return Some(String::from_utf16_lossy(&units));
            }
            let c = match c {
                '\\' => match chars.next()? {
                    'b' => '\u{8}',
                    't' => '\t',
                    'n' => '\n',
                    'f' => '\u{c}',
                    'r' => '\r',
                    'u' => {
                        let digits = chars.as_str().get(..4).filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()))?;
                        chars = chars.as_str()[4..].chars();
                        // As it is: two of them may make one character.
                        units.push(u16::from_str_radix(digits, 16).ok()?);
                        continue;
                    }
                    c @ ('\\' | '"' | '\'' | '/') => c,
                    _ => return None,
                },
                c => c,
            };
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
    }

    /// `true`, `null` and the like, or a number.
    fn literal(&mut self) -> Option<Value> {
        let text = self.take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        Some(match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" | "undefined" => Value::Null,
            // As they are shown; a JSON number cannot hold them.
            "NaN" | "Infinity" | "-Infinity" => Value::String(text.into()),
            _ if text.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') => {
                let radix = |digits: &str, radix| i64::from_str_radix(digits, radix).ok().map(Value::from);
                let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
                match hex {
                    Some(digits) => radix(digits, 16)?,
                    // An octal number, as in old JavaScript.
                    None if text.len() > 1 && text.starts_with('0') && !text.contains(['.', 'e', 'E']) => radix(text, 8)?,
                    None => match text.parse::<i64>() {
                        Ok(n) => Value::from(n),
                        Err(_) => Value::Number(Number::from_f64(text.parse().ok()?)?),
                    },
                }
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_written_json_is_read() {
        let read = |text: &str| from_str::<Value>(text).map(|v| v.to_string()).unwrap_or_default();
        assert_eq!(read("{'url': 'https://h.com/a.png', width: 5,}"), r#"{"url":"https://h.com/a.png","width":5}"#);
        assert_eq!(read("// made by upload.php\n[1, /* two */ .5, true, 'it\\'s \"x\"',]"), r#"[1,0.5,true,"it's \"x\""]"#);
        assert_eq!(read("{\"a\": \"line\nbreak\tand \\ud83d\\ude00\"}"), "{\"a\":\"line\\nbreak\\tand \u{1f600}\"}");
        assert_eq!(read("[1,,0x1F,017,undefined]"), "[1,null,31,15,null]");
    }

    #[test]
    fn what_is_no_json_stays_an_error() {
        for text in ["", "<html>", "{", "[1", "{a}", "{a:1} x", "'open", "{\"a\" 1}", "/* open", "'\\x'", "https://h.com/a.png", "{a-b:1}", "[1 2]"] {
            assert!(from_str::<Value>(text).is_err(), "{text}");
        }
        assert!(from_str::<Value>(&"[".repeat(100_000)).is_err());
    }
}
