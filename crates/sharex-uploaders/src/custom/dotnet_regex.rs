//! .NET regular expressions (`System.Text.RegularExpressions.Regex`) on `fancy_regex`, for the `{regex:...}`
//! function and `=~` in `{json:...}` filters.
//!
//! The pattern is rewritten where the two dialects differ: .NET group numbering (unnamed groups first, then named
//! ones), named groups and back references, `\p{IsBlock}` names, the `n` (explicit capture) inline option, `$` and
//! `\Z` before a final newline, character class subtraction `[a-z-[aeiou]]`, and characters that .NET takes
//! literally (`{` that doesn't start a quantifier, `[` `&` `~` inside a class, `\<` `\>`). What can't be rewritten,
//! balancing groups (`(?<name-other>...)`), is an error, so the upload says why instead of returning nothing.

use std::collections::{BTreeMap, HashMap};

type Result<T> = std::result::Result<T, String>;

/// `RegexOptions` that can be given outside the pattern (Newtonsoft's `/pattern/ims` filter literals).
#[derive(Clone, Copy, Default, Debug)]
pub struct Options {
    pub ignore_case: bool,
    pub multiline: bool,
    pub singleline: bool,
    pub explicit_capture: bool,
}

pub struct DotNetRegex {
    regex: fancy_regex::Regex,
    /// For each .NET group number, the `fancy_regex` groups that make it up (one, or several for a repeated name).
    numbered: BTreeMap<usize, Vec<usize>>,
    /// .NET group name to its number.
    names: HashMap<String, usize>,
}

impl DotNetRegex {
    pub fn new(pattern: &str) -> Result<Self> {
        Self::with_options(pattern, Options::default())
    }

    pub fn with_options(pattern: &str, options: Options) -> Result<Self> {
        let translated = translate(pattern, options)?;
        let regex = fancy_regex::Regex::new(&translated.pattern).map_err(|e| format!("Regex: {e}"))?;
        Ok(Self { regex, numbered: translated.numbered, names: translated.names })
    }

    pub fn is_match(&self, text: &str) -> Result<bool> {
        self.regex.is_match(text).map_err(|e| format!("Regex: {e}"))
    }

    /// `Regex.Match(text)`, then `Groups[group].Value` (`group` is a number or a name; empty for the whole match).
    /// `None` when there is no match; an empty string for a group that doesn't exist or didn't take part.
    pub fn match_group(&self, text: &str, group: &str) -> Result<Option<String>> {
        let Some(captures) = self.regex.captures(text).map_err(|e| format!("Regex: {e}"))? else {
            return Ok(None);
        };
        let number = if group.is_empty() {
            Some(0)
        } else if let Ok(n) = group.trim().parse::<i64>() {
            usize::try_from(n).ok()
        } else {
            self.names.get(group).copied()
        };
        let value = number.map(|n| self.group_text(&captures, n)).unwrap_or_default();
        Ok(Some(value.to_string()))
    }

    /// The text of .NET group `n` in a match: empty when it doesn't exist or didn't take part.
    fn group_text<'t>(&self, captures: &fancy_regex::Captures<'t, str>, n: usize) -> &'t str {
        self.numbered
            .get(&n)
            .and_then(|parts| parts.iter().rev().find_map(|&i| captures.get(i)))
            .map_or("", |m| m.as_str())
    }

    /// `Regex.Replace(text, replacement)`: every match replaced, with .NET's substitutions in `replacement` (`$1`,
    /// `${name}`, `$$`, `$&`, `` $` ``, `$'`, `$+`, `$_`). A `$` that starts none of them, or names a group the pattern
    /// doesn't have, is kept as it is, as .NET keeps it.
    ///
    /// .NET looks for the next match where the last one ended, so an empty one can follow a match right away: `.*` matches
    /// a text and then the nothing after it. `captures_iter` leaves that one out, so it is looked for here.
    pub fn replace_all(&self, text: &str, replacement: &str) -> Result<String> {
        let parts = self.parse_replacement(replacement);
        let last_group = self.numbered.keys().next_back().copied().unwrap_or(0);
        let mut out = String::with_capacity(text.len());
        let mut end = 0;
        let mut replace = |captures: &fancy_regex::Captures<str>| {
            let whole = captures.get(0).expect("a match has group 0");
            out.push_str(&text[end..whole.start()]);
            for part in &parts {
                match part {
                    Substitution::Text(s) => out.push_str(s),
                    Substitution::Group(n) => out.push_str(self.group_text(captures, *n)),
                    Substitution::LastGroup => out.push_str(self.group_text(captures, last_group)),
                    Substitution::Before => out.push_str(&text[..whole.start()]),
                    Substitution::After => out.push_str(&text[whole.end()..]),
                    Substitution::Input => out.push_str(text),
                }
            }
            end = whole.end();
            whole.range()
        };
        for captures in self.regex.captures_iter(text) {
            let matched = replace(&captures.map_err(|e| format!("Regex: {e}"))?);
            if !matched.is_empty()
                && let Some(next) = self.regex.captures_from_pos(text, matched.end).map_err(|e| format!("Regex: {e}"))?
                && next.get(0).is_some_and(|m| m.range() == (matched.end..matched.end))
            {
                replace(&next);
            }
        }
        out.push_str(&text[end..]);
        Ok(out)
    }

    /// A .NET replacement pattern (`RegexParser.ScanReplacement`, `ScanDollar`) as its pieces.
    fn parse_replacement(&self, replacement: &str) -> Vec<Substitution> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut rest = replacement;
        while let Some(at) = rest.find('$') {
            text.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let (part, used) = self.scan_dollar(after);
            match part {
                Some(part) => {
                    if !text.is_empty() {
                        parts.push(Substitution::Text(std::mem::take(&mut text)));
                    }
                    parts.push(part);
                    rest = &after[used..];
                }
                None if after.starts_with('$') => {
                    text.push('$');
                    rest = &after[1..];
                }
                None => {
                    text.push('$');
                    rest = after;
                }
            }
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(Substitution::Text(text));
        }
        parts
    }

    /// What follows a `$`, and how many bytes of it that takes; `None` for a `$` that is kept as text (`$$` included,
    /// which the caller turns into one `$`).
    fn scan_dollar(&self, after: &str) -> (Option<Substitution>, usize) {
        let group = |n: usize| self.numbered.contains_key(&n).then_some(Substitution::Group(n));
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            // Every digit counts, and the number has to be a group (`ScanDecimal`, then `IsCaptureSlot`).
            let number = after[..digits].parse::<usize>().ok().and_then(group);
            return (number, digits);
        }
        if let Some(braced) = after.strip_prefix('{')
            && let Some(close) = braced.find('}')
        {
            let name = &braced[..close];
            let part = if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
                name.parse::<usize>().ok().and_then(group)
            } else if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                self.names.get(name).copied().and_then(group)
            } else {
                None
            };
            return (part, close + 2);
        }
        let part = match after.chars().next() {
            Some('&') => Some(Substitution::Group(0)),
            Some('`') => Some(Substitution::Before),
            Some('\'') => Some(Substitution::After),
            Some('+') => Some(Substitution::LastGroup),
            Some('_') => Some(Substitution::Input),
            _ => None,
        };
        (part, 1)
    }
}

/// A piece of a replacement pattern.
enum Substitution {
    Text(String),
    /// `$1`, `${1}`, `${name}`, `$&` (group 0).
    Group(usize),
    /// `$+`: the group with the highest number.
    LastGroup,
    /// `` $` ``: the input before the match.
    Before,
    /// `$'`: the input after the match.
    After,
    /// `$_`: the whole input.
    Input,
}

struct Translated {
    pattern: String,
    numbered: BTreeMap<usize, Vec<usize>>,
    names: HashMap<String, usize>,
}

/// A piece of the rewritten pattern; group references are resolved once every group is known.
enum Piece {
    Text(String),
    Backref(GroupRef),
    /// `(?(name)yes|no)`.
    Condition(GroupRef),
}

enum GroupRef {
    Number(usize),
    Name(String),
}

#[derive(Clone, Copy)]
struct Flags {
    explicit_capture: bool,
    ignore_whitespace: bool,
    multiline: bool,
}

struct Translator<'a> {
    chars: &'a [char],
    i: usize,
    out: Vec<Piece>,
    flags: Flags,
    /// The flags to restore at each open group's `)`, and any text to add after it.
    stack: Vec<(Flags, &'static str)>,
    /// Capturing groups in `fancy_regex` order, with their .NET name.
    groups: Vec<Option<String>>,
    /// After a quantifier (1) or a lazy one (2): .NET rejects another quantifier there (`a++`), which
    /// `fancy_regex` reads as possessive.
    quantified: u8,
}

impl Translator<'_> {
    fn text(&mut self, s: &str) {
        if let Some(Piece::Text(t)) = self.out.last_mut() {
            t.push_str(s);
        } else {
            self.out.push(Piece::Text(s.to_string()));
        }
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.i + offset).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(k, c)| self.peek(k) == Some(c))
    }

    /// Reads up to `end`, leaving `i` after it.
    fn read_until(&mut self, end: char) -> Option<String> {
        let start = self.i;
        let len = self.chars[start..].iter().position(|&c| c == end)?;
        self.i = start + len + 1;
        Some(self.chars[start..start + len].iter().collect())
    }

    fn push_frame(&mut self) {
        self.stack.push((self.flags, ""));
    }

    fn run(&mut self) -> Result<()> {
        while self.i < self.chars.len() {
            let c = self.chars[self.i];
            let quantified = std::mem::take(&mut self.quantified);
            let check_quantifier = |t: &mut Self| -> Result<()> {
                match (quantified, c) {
                    (0, _) => t.quantified = 1,
                    (1, '?') => t.quantified = 2,
                    _ => return Err(format!("Regex: nested quantifier '{c}'")),
                }
                Ok(())
            };
            match c {
                '\\' => self.escape(false)?,
                '*' | '+' | '?' => {
                    check_quantifier(self)?;
                    self.i += 1;
                    self.text(c.encode_utf8(&mut [0; 4]));
                }
                '(' => self.group()?,
                ')' => {
                    self.i += 1;
                    self.text(")");
                    if let Some((flags, extra)) = self.stack.pop() {
                        self.flags = flags;
                        self.text(extra);
                    }
                }
                '[' => self.class()?,
                '{' => {
                    let quantifier = self.chars[self.i + 1..].iter().position(|&c| c == '}').map(|n| &self.chars[self.i + 1..self.i + 1 + n]);
                    let valid = quantifier.is_some_and(|q| {
                        let s: String = q.iter().collect();
                        let (min, max) = s.split_once(',').unwrap_or((&s, "0"));
                        !min.is_empty() && min.chars().all(|c| c.is_ascii_digit()) && max.chars().all(|c| c.is_ascii_digit())
                    });
                    if valid {
                        check_quantifier(self)?;
                        let q: String = quantifier.unwrap().iter().collect();
                        self.text(&format!("{{{q}}}"));
                        self.i += q.chars().count() + 2;
                    } else {
                        self.text("\\{");
                        self.i += 1;
                    }
                }
                '}' => {
                    self.text("\\}");
                    self.i += 1;
                }
                '$' => {
                    self.i += 1;
                    // .NET's `$` also matches before a final newline; under `m` it matches before any newline, as here.
                    self.text(if self.flags.multiline { "$" } else { "(?=\\n?\\z)" });
                }
                '#' if self.flags.ignore_whitespace => {
                    // A comment to the end of the line: copied as it is, without reading groups or classes in it.
                    let start = self.i;
                    let len = self.chars[start..].iter().position(|&c| c == '\n').unwrap_or(self.chars.len() - start);
                    self.i = start + len;
                    let comment: String = self.chars[start..self.i].iter().collect();
                    self.text(&comment);
                }
                _ => {
                    self.i += 1;
                    self.text(c.encode_utf8(&mut [0; 4]));
                }
            }
        }
        Ok(())
    }

    /// `i` is at `\`.
    fn escape(&mut self, in_class: bool) -> Result<()> {
        let Some(c) = self.peek(1) else {
            return Err("Regex: illegal \\ at end of pattern".into());
        };
        match c {
            'p' | 'P' if self.peek(2) == Some('{') => {
                self.i += 3;
                let name = self.read_until('}').ok_or("Regex: incomplete \\p{X} character escape")?;
                let negated = c == 'P';
                match name.strip_prefix("Is") {
                    Some(block) => {
                        let &(_, from, to) = BLOCKS.iter().find(|(n, _, _)| *n == block).ok_or_else(|| format!("Regex: unknown property '{name}'"))?;
                        self.text(&block_class(from, to, negated, in_class));
                    }
                    None => self.text(&format!("\\{c}{{{name}}}")),
                }
            }
            'k' if !in_class && matches!(self.peek(2), Some('<' | '\'')) => {
                let close = if self.peek(2) == Some('<') { '>' } else { '\'' };
                self.i += 3;
                let name = self.read_until(close).ok_or("Regex: malformed \\k<...> named back reference")?;
                let group = match name.parse::<usize>() {
                    Ok(n) => GroupRef::Number(n),
                    Err(_) => GroupRef::Name(name),
                };
                self.out.push(Piece::Backref(group));
            }
            '0' => {
                // Octal: `\0` and up to two more octal digits.
                self.i += 2;
                let mut value = 0u32;
                for _ in 0..2 {
                    match self.peek(0).and_then(|d| d.to_digit(8)) {
                        Some(d) => {
                            value = value * 8 + d;
                            self.i += 1;
                        }
                        None => break,
                    }
                }
                self.text(&format!("\\x{{{value:X}}}"));
            }
            '1'..='9' if !in_class => {
                self.i += 1;
                let start = self.i;
                while self.peek(0).is_some_and(|d| d.is_ascii_digit()) {
                    self.i += 1;
                }
                let n: String = self.chars[start..self.i].iter().collect();
                self.out.push(Piece::Backref(GroupRef::Number(n.parse().map_err(|_| "Regex: bad back reference")?)));
            }
            'Z' if !in_class => {
                self.i += 2;
                self.text("(?=\\n?\\z)");
            }
            'c' => {
                let letter = self.peek(2).filter(|l| l.is_ascii_alphabetic() || "@[\\]^_".contains(*l)).ok_or("Regex: missing control character")?;
                self.i += 3;
                self.text(&format!("\\x{{{:X}}}", (letter.to_ascii_uppercase() as u32) & 0x1F));
            }
            'b' if in_class => {
                self.i += 2;
                self.text("\\x{8}");
            }
            // `\<name>` and `\'name'` are back references in .NET; anything else after `\<` is the text itself.
            '<' | '\'' if !in_class && self.backref_name(if c == '<' { '>' } else { '\'' }).is_some() => {
                let group = self.backref_name(if c == '<' { '>' } else { '\'' }).unwrap_or(GroupRef::Number(0));
                self.i += 2;
                self.read_until(if c == '<' { '>' } else { '\'' });
                self.out.push(Piece::Backref(group));
            }
            'K' if !in_class => return Err("Regex: unrecognized escape sequence \\K".into()),
            // Word boundaries in `fancy_regex`, the characters themselves in .NET.
            '<' | '>' => {
                self.i += 2;
                self.text(&format!("\\x{{{:X}}}", c as u32));
            }
            _ => {
                self.i += 2;
                self.text(&format!("\\{c}"));
            }
        }
        Ok(())
    }

    /// Opens a capturing group as `((?:`. `fancy_regex` keeps an inline option such as `(?i)` on after a
    /// capturing group's `)`, where .NET ends it; it does end it at a non-capturing group's.
    fn capture(&mut self) {
        self.stack.push((self.flags, ")"));
        self.text("((?:");
    }

    /// After `\<` or `\'` (`i` at the `\`): a group number, or a name that starts with a letter or `_`.
    fn backref_name(&self, close: char) -> Option<GroupRef> {
        let rest = self.chars.get(self.i + 2..)?;
        let n = rest.iter().position(|&c| c == close)?;
        let name: String = rest[..n].iter().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
            name.parse().ok().map(GroupRef::Number)
        } else if name.chars().next().is_some_and(|c| word(c) && !c.is_ascii_digit()) && name.chars().all(word) {
            Some(GroupRef::Name(name))
        } else {
            None
        }
    }

    /// `i` is at `(`.
    fn group(&mut self) -> Result<()> {
        if self.peek(1) != Some('?') {
            self.i += 1;
            if self.flags.explicit_capture {
                self.push_frame();
                self.text("(?:");
            } else {
                self.groups.push(None);
                self.capture();
            }
            return Ok(());
        }
        if self.starts_with("(?#") {
            let start = self.i;
            self.i += 3;
            self.read_until(')').ok_or("Regex: unterminated (?#...) comment")?;
            let comment: String = self.chars[start..self.i].iter().collect();
            self.text(&comment);
            return Ok(());
        }
        let named = (self.starts_with("(?<") && !matches!(self.peek(3), Some('=' | '!'))) || self.starts_with("(?'");
        if named {
            let close = if self.peek(2) == Some('<') { '>' } else { '\'' };
            self.i += 3;
            let name = self.read_until(close).ok_or("Regex: unrecognized grouping construct")?;
            if name.contains('-') {
                return Err(format!("Regex: balancing groups such as (?<{name}>...) aren't supported"));
            }
            if name.is_empty() || name == "0" {
                return Err("Regex: invalid group name".into());
            }
            self.groups.push(Some(name));
            self.capture();
            return Ok(());
        }
        if self.starts_with("(?(") {
            self.i += 3;
            self.push_frame();
            // `(?(name)yes|no)` tests a group; `(?(?=x)yes|no)` and `(?(x)yes|no)` a look-ahead, which
            // `fancy_regex` writes `(?((?=x))yes|no)`.
            let len = self.chars[self.i..].iter().position(|&c| c == ')').ok_or("Regex: unterminated (?(...) condition")?;
            let name: String = self.chars[self.i..self.i + len].iter().collect();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                self.i += len + 1;
                let group = match name.parse::<usize>() {
                    Ok(n) => GroupRef::Number(n),
                    Err(_) => GroupRef::Name(name),
                };
                self.out.push(Piece::Condition(group));
            } else {
                self.stack.push((self.flags, ")"));
                self.text(if self.peek(0) == Some('?') { "(?((" } else { "(?((?=" });
            }
            return Ok(());
        }
        // Inline options: `(?imnsx-imnsx)` and `(?imnsx-imnsx:...)`.
        let flags_len = self.chars[self.i + 2..].iter().position(|c| !"imnsx-".contains(*c)).unwrap_or(0);
        let after = self.peek(2 + flags_len);
        if flags_len > 0 && matches!(after, Some(')' | ':')) {
            let spec: String = self.chars[self.i + 2..self.i + 2 + flags_len].iter().collect();
            self.i += 3 + flags_len;
            let scoped = after == Some(':');
            if scoped {
                self.push_frame();
            }
            let mut on = true;
            let mut kept = String::new();
            for f in spec.chars() {
                match f {
                    '-' => on = false,
                    'n' => self.flags.explicit_capture = on,
                    'x' => self.flags.ignore_whitespace = on,
                    'm' => self.flags.multiline = on,
                    _ => {}
                }
                if f != 'n' {
                    kept.push(f);
                }
            }
            let kept = kept.trim_end_matches('-');
            match (kept.is_empty(), scoped) {
                (true, true) => self.text("(?:"),
                (true, false) => {}
                (false, true) => self.text(&format!("(?{kept}:")),
                (false, false) => self.text(&format!("(?{kept})")),
            }
            return Ok(());
        }
        if self.peek(2) == Some('P') {
            return Err("Regex: unrecognized grouping construct (?P".into());
        }
        // `(?:`, `(?=`, `(?!`, `(?<=`, `(?<!`, `(?>` and anything else `fancy_regex` reads itself.
        self.push_frame();
        self.text("(?");
        self.i += 2;
        Ok(())
    }

    /// `i` is at `[`.
    fn class(&mut self) -> Result<()> {
        self.i += 1;
        // .NET subtracts from what the `^` leaves (`[^a-z-[é]]` is neither a letter nor é), Rust negates what the
        // subtraction leaves, so the negated part is a class of its own.
        let negated = self.peek(0) == Some('^');
        if negated {
            self.i += 1;
        }
        self.text(if negated { "[[^" } else { "[" });
        let mut first = true;
        // Whether the last item was a single character that a `-` can make a range from, and whether the last item
        // was a range's `-`. .NET takes any other `-` literally (`[\w-.]`, `[%--]`); Rust would read a range or `--`.
        let mut can_start_range = false;
        let mut after_dash = false;
        loop {
            let Some(c) = self.peek(0) else {
                return Err("Regex: unterminated [] set".into());
            };
            let single = match c {
                // .NET doesn't start a range from a class or from `\-`.
                '\\' => !matches!(self.peek(1), Some('w' | 'W' | 's' | 'S' | 'd' | 'D' | 'p' | 'P' | '-')),
                ']' if !first => false,
                '-' if !first && self.peek(1) == Some('[') => false,
                _ => true,
            };
            if c == '-' && can_start_range && !after_dash && !matches!(self.peek(1), Some(']' | '[') | None) {
                self.i += 1;
                self.text("-");
                can_start_range = false;
                after_dash = true;
                first = false;
                continue;
            }
            can_start_range = single && !after_dash;
            after_dash = false;
            match c {
                ']' if !first => {
                    self.i += 1;
                    self.text(if negated { "]]" } else { "]" });
                    return Ok(());
                }
                '\\' => self.escape(true)?,
                // Subtraction: `[a-z-[aeiou]]`.
                '-' if !first && self.peek(1) == Some('[') => {
                    self.i += 1;
                    self.text(if negated { "]--" } else { "--" });
                    self.class()?;
                    if self.peek(0) != Some(']') {
                        return Err("Regex: a subtraction must be the last element in a character class".into());
                    }
                    self.i += 1;
                    self.text("]");
                    return Ok(());
                }
                // Literal in a .NET class, operators or ignored in a Rust one.
                ']' | '[' | '&' | '~' | '#' | '-' => {
                    self.i += 1;
                    self.text(&format!("\\x{{{:X}}}", c as u32));
                }
                c if c.is_whitespace() => {
                    self.i += 1;
                    self.text(&format!("\\x{{{:X}}}", c as u32));
                }
                c => {
                    self.i += 1;
                    self.text(c.encode_utf8(&mut [0; 4]));
                }
            }
            first = false;
        }
    }
}

/// `\p{IsBlock}` as a class. The surrogate blocks match nothing in UTF-8 text (and `\P` of them, everything).
fn block_class(from: u32, to: u32, negated: bool, in_class: bool) -> String {
    let (from, to, negated) = if (0xD800..=0xDFFF).contains(&from) { (0, 0x10FFFF, !negated) } else { (from, to, negated) };
    let range = format!("\\x{{{from:X}}}-\\x{{{to:X}}}");
    match (negated, in_class) {
        (false, true) => range,
        (false, false) => format!("[{range}]"),
        (true, _) => format!("[^{range}]"),
    }
}

fn translate(pattern: &str, options: Options) -> Result<Translated> {
    let chars: Vec<char> = pattern.chars().collect();
    let flags = Flags { explicit_capture: options.explicit_capture, ignore_whitespace: false, multiline: options.multiline };
    let mut t = Translator { chars: &chars, i: 0, out: Vec::new(), flags, stack: Vec::new(), groups: Vec::new(), quantified: 0 };
    t.run()?;

    // .NET numbers the unnamed groups first, keeps the number of a group named with one (`(?<5>...)`), then gives
    // each name, in the order it first appears, the lowest number still free (`AssignNameSlots`).
    let mut numbered: BTreeMap<usize, Vec<usize>> = BTreeMap::from([(0, vec![0])]);
    let mut unnamed = 0;
    for (k, g) in t.groups.iter().enumerate() {
        match g {
            None => {
                unnamed += 1;
                numbered.entry(unnamed).or_default().push(k + 1);
            }
            Some(name) => {
                if let Ok(n) = name.parse::<usize>() {
                    numbered.entry(n).or_default().push(k + 1);
                }
            }
        }
    }
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut next = 1;
    for (k, g) in t.groups.iter().enumerate() {
        let Some(name) = g.as_ref().filter(|name| name.parse::<usize>().is_err()) else {
            continue;
        };
        match names.get(name) {
            Some(n) => numbered.entry(*n).or_default().push(k + 1),
            None => {
                while numbered.contains_key(&next) {
                    next += 1;
                }
                names.insert(name.clone(), next);
                numbered.insert(next, vec![k + 1]);
            }
        }
    }
    let resolve = |group: &GroupRef| -> Result<usize> {
        let n = match group {
            GroupRef::Number(n) => Some(*n),
            GroupRef::Name(name) => names.get(name).copied().or_else(|| name.parse().ok()),
        };
        n.and_then(|n| numbered.get(&n)).and_then(|parts| parts.last().copied()).ok_or_else(|| match group {
            GroupRef::Number(n) => format!("Regex: reference to undefined group number {n}"),
            GroupRef::Name(name) => format!("Regex: reference to undefined group name '{name}'"),
        })
    };

    let mut prefix = String::new();
    for (on, flag) in [(options.ignore_case, 'i'), (options.multiline, 'm'), (options.singleline, 's')] {
        if on {
            prefix.push(flag);
        }
    }
    let mut out = if prefix.is_empty() { String::new() } else { format!("(?{prefix})") };
    for piece in &t.out {
        match piece {
            Piece::Text(s) => out.push_str(s),
            Piece::Backref(g) => out.push_str(&format!("(?:\\{})", resolve(g)?)),
            Piece::Condition(g) => match resolve(g) {
                Ok(n) => out.push_str(&format!("(?({n})")),
                // Not a group: .NET reads `(?(expr)yes|no)` as a look-ahead condition.
                Err(_) => match g {
                    GroupRef::Name(name) => out.push_str(&format!("(?((?={name}))")),
                    GroupRef::Number(_) => return Err(resolve(g).unwrap_err()),
                },
            },
        }
    }
    Ok(Translated { pattern: out, numbered, names })
}

/// .NET's `\p{IsBlock}` names (`RegexCharClass`, .NET 11) and their ranges, without the `Is`.
const BLOCKS: &[(&str, u32, u32)] = &[
    ("AlphabeticPresentationForms", 0xFB00, 0xFB4F),
    ("Arabic", 0x0600, 0x06FF),
    ("ArabicExtended-A", 0x08A0, 0x08FF),
    ("ArabicExtended-B", 0x0870, 0x089F),
    ("ArabicPresentationForms-A", 0xFB50, 0xFDFF),
    ("ArabicPresentationForms-B", 0xFE70, 0xFEFF),
    ("ArabicSupplement", 0x0750, 0x077F),
    ("Armenian", 0x0530, 0x058F),
    ("Arrows", 0x2190, 0x21FF),
    ("Balinese", 0x1B00, 0x1B7F),
    ("Bamum", 0xA6A0, 0xA6FF),
    ("BasicLatin", 0x0000, 0x007F),
    ("Batak", 0x1BC0, 0x1BFF),
    ("Bengali", 0x0980, 0x09FF),
    ("BlockElements", 0x2580, 0x259F),
    ("Bopomofo", 0x3100, 0x312F),
    ("BopomofoExtended", 0x31A0, 0x31BF),
    ("BoxDrawing", 0x2500, 0x257F),
    ("BraillePatterns", 0x2800, 0x28FF),
    ("Buginese", 0x1A00, 0x1A1F),
    ("Buhid", 0x1740, 0x175F),
    ("CJKCompatibility", 0x3300, 0x33FF),
    ("CJKCompatibilityForms", 0xFE30, 0xFE4F),
    ("CJKCompatibilityIdeographs", 0xF900, 0xFAFF),
    ("CJKRadicalsSupplement", 0x2E80, 0x2EFF),
    ("CJKStrokes", 0x31C0, 0x31EF),
    ("CJKSymbolsandPunctuation", 0x3000, 0x303F),
    ("CJKUnifiedIdeographs", 0x4E00, 0x9FFF),
    ("CJKUnifiedIdeographsExtensionA", 0x3400, 0x4DBF),
    ("Cham", 0xAA00, 0xAA5F),
    ("Cherokee", 0x13A0, 0x13FF),
    ("CherokeeSupplement", 0xAB70, 0xABBF),
    ("CombiningDiacriticalMarks", 0x0300, 0x036F),
    ("CombiningDiacriticalMarksExtended", 0x1AB0, 0x1AFF),
    ("CombiningDiacriticalMarksSupplement", 0x1DC0, 0x1DFF),
    ("CombiningDiacriticalMarksforSymbols", 0x20D0, 0x20FF),
    ("CombiningHalfMarks", 0xFE20, 0xFE2F),
    ("CombiningMarksforSymbols", 0x20D0, 0x20FF),
    ("CommonIndicNumberForms", 0xA830, 0xA83F),
    ("ControlPictures", 0x2400, 0x243F),
    ("Coptic", 0x2C80, 0x2CFF),
    ("CurrencySymbols", 0x20A0, 0x20CF),
    ("Cyrillic", 0x0400, 0x04FF),
    ("CyrillicExtended-A", 0x2DE0, 0x2DFF),
    ("CyrillicExtended-B", 0xA640, 0xA69F),
    ("CyrillicExtended-C", 0x1C80, 0x1C8F),
    ("CyrillicSupplement", 0x0500, 0x052F),
    ("Devanagari", 0x0900, 0x097F),
    ("DevanagariExtended", 0xA8E0, 0xA8FF),
    ("Dingbats", 0x2700, 0x27BF),
    ("EnclosedAlphanumerics", 0x2460, 0x24FF),
    ("EnclosedCJKLettersandMonths", 0x3200, 0x32FF),
    ("Ethiopic", 0x1200, 0x137F),
    ("EthiopicExtended", 0x2D80, 0x2DDF),
    ("EthiopicExtended-A", 0xAB00, 0xAB2F),
    ("EthiopicSupplement", 0x1380, 0x139F),
    ("GeneralPunctuation", 0x2000, 0x206F),
    ("GeometricShapes", 0x25A0, 0x25FF),
    ("Georgian", 0x10A0, 0x10FF),
    ("GeorgianExtended", 0x1C90, 0x1CBF),
    ("GeorgianSupplement", 0x2D00, 0x2D2F),
    ("Glagolitic", 0x2C00, 0x2C5F),
    ("Greek", 0x0370, 0x03FF),
    ("GreekExtended", 0x1F00, 0x1FFF),
    ("GreekandCoptic", 0x0370, 0x03FF),
    ("Gujarati", 0x0A80, 0x0AFF),
    ("Gurmukhi", 0x0A00, 0x0A7F),
    ("HalfwidthandFullwidthForms", 0xFF00, 0xFFEF),
    ("HangulCompatibilityJamo", 0x3130, 0x318F),
    ("HangulJamo", 0x1100, 0x11FF),
    ("HangulJamoExtended-A", 0xA960, 0xA97F),
    ("HangulJamoExtended-B", 0xD7B0, 0xD7FF),
    ("HangulSyllables", 0xAC00, 0xD7AF),
    ("Hanunoo", 0x1720, 0x173F),
    ("Hebrew", 0x0590, 0x05FF),
    ("HighPrivateUseSurrogates", 0xDB80, 0xDBFF),
    ("HighSurrogates", 0xD800, 0xDB7F),
    ("Hiragana", 0x3040, 0x309F),
    ("IPAExtensions", 0x0250, 0x02AF),
    ("IdeographicDescriptionCharacters", 0x2FF0, 0x2FFF),
    ("Javanese", 0xA980, 0xA9DF),
    ("Kanbun", 0x3190, 0x319F),
    ("KangxiRadicals", 0x2F00, 0x2FDF),
    ("Kannada", 0x0C80, 0x0CFF),
    ("Katakana", 0x30A0, 0x30FF),
    ("KatakanaPhoneticExtensions", 0x31F0, 0x31FF),
    ("KayahLi", 0xA900, 0xA92F),
    ("Khmer", 0x1780, 0x17FF),
    ("KhmerSymbols", 0x19E0, 0x19FF),
    ("Lao", 0x0E80, 0x0EFF),
    ("Latin-1Supplement", 0x0080, 0x00FF),
    ("LatinExtended-A", 0x0100, 0x017F),
    ("LatinExtended-B", 0x0180, 0x024F),
    ("LatinExtended-C", 0x2C60, 0x2C7F),
    ("LatinExtended-D", 0xA720, 0xA7FF),
    ("LatinExtended-E", 0xAB30, 0xAB6F),
    ("LatinExtendedAdditional", 0x1E00, 0x1EFF),
    ("Lepcha", 0x1C00, 0x1C4F),
    ("LetterlikeSymbols", 0x2100, 0x214F),
    ("Limbu", 0x1900, 0x194F),
    ("Lisu", 0xA4D0, 0xA4FF),
    ("LowSurrogates", 0xDC00, 0xDFFF),
    ("Malayalam", 0x0D00, 0x0D7F),
    ("Mandaic", 0x0840, 0x085F),
    ("MathematicalOperators", 0x2200, 0x22FF),
    ("MeeteiMayek", 0xABC0, 0xABFF),
    ("MeeteiMayekExtensions", 0xAAE0, 0xAAFF),
    ("MiscellaneousMathematicalSymbols-A", 0x27C0, 0x27EF),
    ("MiscellaneousMathematicalSymbols-B", 0x2980, 0x29FF),
    ("MiscellaneousSymbols", 0x2600, 0x26FF),
    ("MiscellaneousSymbolsandArrows", 0x2B00, 0x2BFF),
    ("MiscellaneousTechnical", 0x2300, 0x23FF),
    ("ModifierToneLetters", 0xA700, 0xA71F),
    ("Mongolian", 0x1800, 0x18AF),
    ("Myanmar", 0x1000, 0x109F),
    ("MyanmarExtended-A", 0xAA60, 0xAA7F),
    ("MyanmarExtended-B", 0xA9E0, 0xA9FF),
    ("NKo", 0x07C0, 0x07FF),
    ("NewTaiLue", 0x1980, 0x19DF),
    ("NumberForms", 0x2150, 0x218F),
    ("Ogham", 0x1680, 0x169F),
    ("OlChiki", 0x1C50, 0x1C7F),
    ("OpticalCharacterRecognition", 0x2440, 0x245F),
    ("Oriya", 0x0B00, 0x0B7F),
    ("Phags-pa", 0xA840, 0xA87F),
    ("PhoneticExtensions", 0x1D00, 0x1D7F),
    ("PhoneticExtensionsSupplement", 0x1D80, 0x1DBF),
    ("PrivateUse", 0xE000, 0xF8FF),
    ("PrivateUseArea", 0xE000, 0xF8FF),
    ("Rejang", 0xA930, 0xA95F),
    ("Runic", 0x16A0, 0x16FF),
    ("Samaritan", 0x0800, 0x083F),
    ("Saurashtra", 0xA880, 0xA8DF),
    ("Sinhala", 0x0D80, 0x0DFF),
    ("SmallFormVariants", 0xFE50, 0xFE6F),
    ("SpacingModifierLetters", 0x02B0, 0x02FF),
    ("Specials", 0xFFF0, 0xFFFF),
    ("Sundanese", 0x1B80, 0x1BBF),
    ("SundaneseSupplement", 0x1CC0, 0x1CCF),
    ("SuperscriptsandSubscripts", 0x2070, 0x209F),
    ("SupplementalArrows-A", 0x27F0, 0x27FF),
    ("SupplementalArrows-B", 0x2900, 0x297F),
    ("SupplementalMathematicalOperators", 0x2A00, 0x2AFF),
    ("SupplementalPunctuation", 0x2E00, 0x2E7F),
    ("SylotiNagri", 0xA800, 0xA82F),
    ("Syriac", 0x0700, 0x074F),
    ("SyriacSupplement", 0x0860, 0x086F),
    ("Tagalog", 0x1700, 0x171F),
    ("Tagbanwa", 0x1760, 0x177F),
    ("TaiLe", 0x1950, 0x197F),
    ("TaiTham", 0x1A20, 0x1AAF),
    ("TaiViet", 0xAA80, 0xAADF),
    ("Tamil", 0x0B80, 0x0BFF),
    ("Telugu", 0x0C00, 0x0C7F),
    ("Thaana", 0x0780, 0x07BF),
    ("Thai", 0x0E00, 0x0E7F),
    ("Tibetan", 0x0F00, 0x0FFF),
    ("Tifinagh", 0x2D30, 0x2D7F),
    ("UnifiedCanadianAboriginalSyllabics", 0x1400, 0x167F),
    ("UnifiedCanadianAboriginalSyllabicsExtended", 0x18B0, 0x18FF),
    ("Vai", 0xA500, 0xA63F),
    ("VariationSelectors", 0xFE00, 0xFE0F),
    ("VedicExtensions", 0x1CD0, 0x1CFF),
    ("VerticalForms", 0xFE10, 0xFE1F),
    ("YiRadicals", 0xA490, 0xA4CF),
    ("YiSyllables", 0xA000, 0xA48F),
    ("YijingHexagramSymbols", 0x4DC0, 0x4DFF),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn group(pattern: &str, input: &str, group: &str) -> Option<String> {
        DotNetRegex::new(pattern).unwrap().match_group(input, group).unwrap()
    }

    #[test]
    fn translates() {
        assert_eq!(group(r#"href="(.+?)""#, r#"<a href="https://q/r">"#, "1").as_deref(), Some("https://q/r"));
        // Unnamed groups are numbered before named ones, as in .NET.
        assert_eq!(group(r"(?<a>x)(y)", "xy", "1").as_deref(), Some("y"));
        assert_eq!(group(r"(?<a>x)(y)", "xy", "2").as_deref(), Some("x"));
        assert_eq!(group(r"\p{IsCyrillic}+", "abc Жук", "").as_deref(), Some("Жук"));
        assert_eq!(group(r"[^\p{IsBasicLatin}]+", "abc日本", "").as_deref(), Some("日本"));
        assert_eq!(group(r"\p{IsHighSurrogates}", "😀", ""), None);
        assert_eq!(group(r"\P{IsHighSurrogates}", "😀", "").as_deref(), Some("😀"));
        assert_eq!(group(r"a$", "a\n", "").as_deref(), Some("a"));
        assert_eq!(group(r"[a-z-[aeiou]]+", "aebcd", "").as_deref(), Some("bcd"));
        assert_eq!(group(r"[^a-z-[12]]+", "ae1234!", "").as_deref(), Some("34!"));
        assert_eq!(group(r"[a-z-[^aeiou-[e]]]+", "bcoaed", "").as_deref(), Some("oae"));
        assert_eq!(group(r"x{,2}", "x{,2}", "").as_deref(), Some("x{,2}"));
        assert_eq!(group(r"(a)?(?(1)b|c)", "c", "").as_deref(), Some("c"));
        assert_eq!(group(r"(a)?(?(1)b|c)", "ab", "").as_deref(), Some("ab"));
        assert_eq!(group(r"(?(?=a)ab|c)", "ab", "").as_deref(), Some("ab"));
    }

    #[test]
    fn rejects_what_dotnet_rejects_or_rust_cannot_run() {
        let error = |pattern: &str| DotNetRegex::new(pattern).err().unwrap_or_default();
        assert!(error(r"(?<open>a)(?<close-open>b)").contains("balancing groups"));
        assert!(error(r"(?<-open>b)").contains("balancing groups"));
        assert!(error(r"a++").contains("nested quantifier"));
        assert!(error(r"a{2}*").contains("nested quantifier"));
        assert!(DotNetRegex::new(r"a+?").is_ok());
        assert!(error(r"\p{IsNotABlock}").contains("unknown property"));
        assert!(error(r"[a-z-[a]b]").contains("last element"));
        assert!(error(r"\k<nope>").contains("undefined group name"));
    }

    #[test]
    fn replaces_with_dotnet_substitutions() {
        let replace = |pattern: &str, input: &str, replacement: &str| DotNetRegex::new(pattern).unwrap().replace_all(input, replacement).unwrap();
        // The number is every digit after `$`, so a letter or `_` after it is text, not part of a group name.
        assert_eq!(replace(r"(\w+)\.png", "a.png b.png", "$1_thumb.jpg"), "a_thumb.jpg b_thumb.jpg");
        assert_eq!(replace(r"(?<name>\w+)@(\w+)", "me@host", "${name} at $1"), "me at host");
        assert_eq!(replace(r"(?<name>\w+)@(\w+)", "me@host", "${2}/${name}"), "me/me");
        assert_eq!(replace("b", "abc", "[$&|$`|$'|$_]"), "a[b|a|c|abc]c");
        assert_eq!(replace("(a)(b)?", "a", "<$+>"), "<>");
        // `$$` is one `$`; a `$` before anything else, or before a group that doesn't exist, stays as it is.
        assert_eq!(replace("x", "x", "$$1 $abc $9 ${nope} $"), "$1 $abc $9 ${nope} $");
        assert_eq!(replace("^http:", "http://a/http:", "https:"), "https://a/http:");
        assert_eq!(replace("z", "abc", "$1"), "abc");
        assert_eq!(replace("", "ab", "-"), "-a-b-");
        // An empty match right after another one, as `Regex.Replace` has it.
        assert_eq!(replace(".*", "ab", "-"), "--");
        assert_eq!(replace("b?", "abbc", "-"), "-a---c-");
        assert_eq!(replace(r"\G\w*", "ab cd", "-"), "-- cd");
        assert_eq!(replace(r"\G", "ab", "-"), "-ab");
        assert_eq!(replace(".+", "ab", "<$&>"), "<ab>");
    }

    #[test]
    fn filter_options() {
        let options = Options { ignore_case: true, ..Default::default() };
        assert!(DotNetRegex::with_options("ABC", options).unwrap().is_match("xabcx").unwrap());
        let options = Options { explicit_capture: true, ..Default::default() };
        assert_eq!(DotNetRegex::with_options("(a)(?<n>b)", options).unwrap().match_group("ab", "1").unwrap().as_deref(), Some("b"));
    }
}
