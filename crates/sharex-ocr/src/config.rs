//! Reads the few values the OCR pipeline needs from a PaddleOCR `inference.yml` file (`ModelConfig.cs`). The files are
//! plain YAML written by PyYAML, so reading `key: value` lines and `- item` lists is enough and avoids a YAML
//! dependency.

use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, bail};

pub(crate) struct ModelConfig {
    lines: Vec<String>,
}

impl ModelConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.is_file() {
            bail!("{}", sharex_l10n::tr(sharex_l10n::tools::OCR_ModelConfigMissing));
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
        Ok(Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        Self { lines: text.lines().map(str::to_owned).collect() }
    }

    /// The value of the first `key: value` line, or `default` when it is missing or doesn't parse.
    pub fn parsed<T: FromStr>(&self, key: &str, default: T) -> T {
        self.scalar(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    pub fn floats<const N: usize>(&self, key: &str, default: [f32; N]) -> [f32; N] {
        let items = self.list(key);
        if items.len() != N {
            return default;
        }
        let mut values = [0.0; N];
        for (value, item) in values.iter_mut().zip(&items) {
            match item.parse() {
                Ok(v) => *value = v,
                Err(_) => return default,
            }
        }
        values
    }

    /// The first `key: value` line with a value, at any depth.
    pub fn scalar(&self, key: &str) -> Option<String> {
        let prefix = format!("{key}:");
        self.lines.iter().find_map(|line| {
            let value = line.trim().strip_prefix(&prefix)?.trim();
            (!value.is_empty()).then(|| unquote(value))
        })
    }

    /// The `- item` lines that follow the first `key:` line. PyYAML writes the items at the indentation of the key.
    pub fn list(&self, key: &str) -> Vec<String> {
        let header = format!("{key}:");
        let Some(start) = self.lines.iter().position(|line| line.trim() == header) else {
            return Vec::new();
        };
        let indent = indent_of(&self.lines[start]);
        let mut items = Vec::new();
        for line in &self.lines[start + 1..] {
            let item_indent = indent_of(line);
            let rest = &line[item_indent..];
            if item_indent < indent || !rest.starts_with("- ") {
                break;
            }
            items.push(unquote(&rest[2..]));
        }
        items
    }
}

fn indent_of(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        return unescape(&value[1..value.len() - 1]);
    }
    // A plain scalar cannot end with spaces, so anything after the value is formatting.
    value.trim_end().to_owned()
}

// The escapes of a double-quoted YAML scalar.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let hex = |chars: &mut std::str::Chars, n: usize| {
            let digits: String = chars.by_ref().take(n).collect();
            u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32)
        };
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('x') => out.extend(hex(&mut chars, 2)),
            Some('u') => out.extend(hex(&mut chars, 4)),
            Some('U') => out.extend(hex(&mut chars, 8)),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DET: &str = "PostProcess:\n  box_thresh: 0.45\n  max_candidates: 3000\n  thresh: 0.2\n  unclip_ratio: 1.4\nPreProcess:\n  transform_ops:\n  - NormalizeImage:\n      mean:\n      - 0.485\n      - 0.456\n      - 0.406\n      std:\n      - 0.229\n      - 0.224\n      - 0.225\n";

    #[test]
    fn reads_scalars_and_lists() {
        let config = ModelConfig::parse(DET);
        assert_eq!(config.parsed::<f32>("thresh", 0.3), 0.2);
        assert_eq!(config.parsed::<f32>("box_thresh", 0.6), 0.45);
        assert_eq!(config.parsed::<usize>("max_candidates", 1000), 3000);
        assert_eq!(config.floats("mean", [0.0; 3]), [0.485, 0.456, 0.406]);
        assert_eq!(config.floats("std", [0.0; 3]), [0.229, 0.224, 0.225]);
        assert_eq!(config.parsed::<f32>("missing", 1.5), 1.5);
        assert_eq!(config.floats("mean", [0.0; 4]), [0.0; 4]);
    }

    #[test]
    fn unquotes_dictionary_items() {
        let config = ModelConfig::parse("character_dict:\n- '!'\n- ''''\n- '\"'\n- a\n- \"\\u00e9\"\nnext: 1\n");
        assert_eq!(config.list("character_dict"), ["!", "'", "\"", "a", "é"]);
    }
}
