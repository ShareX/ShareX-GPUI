//! JSONPath as custom uploaders use it: Newtonsoft's `JToken.SelectToken` (`JPath`). Fields `a.b`, `['c d']`,
//! wildcards `*` and `[*]`, indexes `[0]`, unions `[0,2]` and `['a','b']`, slices `[1:5:2]`, recursive descent `..`,
//! and filters `[?(@.size > 10 && @.name =~ /x/i)]` with `== != <> === !== < <= > >= =~`, `&&` and `||`.
//!
//! As `SelectToken` does, a path that doesn't parse or that matches more than one token is an error, and one that
//! matches nothing gives no value. Kept from the earlier Rust parser, where `SelectToken` throws: `$[0]` addresses the
//! root (C# reads it as a field named `$`), `["name"]` takes double quotes, and `[-1]` counts from the end.

use serde_json::{Number, Value};
use std::cmp::Ordering;

type Result<T> = std::result::Result<T, String>;

enum Filter {
    /// `$` inside a filter expression.
    Root,
    /// `.name`, `['name']`, or `.*` (`None`).
    Field(Option<String>),
    /// `['a','b']`.
    Fields(Vec<String>),
    /// `..name`, `..['name']`, or `..*` (`None`).
    Scan(Option<String>),
    /// `..['a','b']`.
    ScanFields(Vec<String>),
    /// `[0]`, or `[*]` (`None`).
    Index(Option<i64>),
    /// `[0,2]`.
    Indexes(Vec<i64>),
    Slice { start: Option<i64>, end: Option<i64>, step: Option<i64> },
    /// `[?(...)]`.
    Query(Expr),
    /// `..[?(...)]`.
    QueryScan(Expr),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Exists,
    Equals,
    NotEquals,
    StrictEquals,
    StrictNotEquals,
    RegexEquals,
    LessThan,
    LessThanOrEquals,
    GreaterThan,
    GreaterThanOrEquals,
}

enum Side {
    Path(Vec<Filter>),
    Value(Value),
}

enum Expr {
    Compare { op: Op, left: Side, right: Option<Side> },
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

struct Parser {
    chars: Vec<char>,
    i: usize,
}

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(message.into())
}

impl Parser {
    fn at(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    fn eat_whitespace(&mut self) {
        while self.at() == Some(' ') {
            self.i += 1;
        }
    }

    fn ensure_length(&self, message: &str) -> Result<()> {
        if self.i >= self.chars.len() { err(message) } else { Ok(()) }
    }

    fn matches(&mut self, s: &str) -> bool {
        let n = s.chars().count();
        if self.chars.get(self.i..self.i + n).is_some_and(|w| w.iter().copied().eq(s.chars())) {
            self.i += n;
            true
        } else {
            false
        }
    }

    fn substring(&self, start: usize, end: usize) -> String {
        self.chars[start..end].iter().collect()
    }

    /// `ParseMain`.
    fn parse_main(&mut self) -> Result<Vec<Filter>> {
        let mut filters = Vec::new();
        self.eat_whitespace();
        if self.i == self.chars.len() {
            return Ok(filters);
        }
        let mut part_start = self.i;
        if self.at() == Some('$') {
            if self.chars.len() == 1 {
                return Ok(filters);
            }
            if matches!(self.chars.get(self.i + 1), Some('.' | '[')) {
                self.i += 1;
                part_start = self.i;
            }
        }
        if !self.parse_path(&mut filters, part_start, false)? {
            let last = self.i;
            self.eat_whitespace();
            if self.i < self.chars.len() {
                return err(format!("Unexpected character while parsing path: {}", self.chars[last]));
            }
        }
        Ok(filters)
    }

    /// `ParsePath`: returns whether it reached the end of the path.
    fn parse_path(&mut self, filters: &mut Vec<Filter>, mut part_start: usize, query: bool) -> Result<bool> {
        let mut scan = false;
        let mut following_indexer = false;
        let mut following_dot = false;
        let mut ended = false;
        let member = |name: String, scan: bool| {
            let name = if name == "*" { None } else { Some(name) };
            if scan { Filter::Scan(name) } else { Filter::Field(name) }
        };
        while self.i < self.chars.len() && !ended {
            let c = self.chars[self.i];
            match c {
                '[' | '(' => {
                    if self.i > part_start {
                        filters.push(member(self.substring(part_start, self.i), scan));
                        scan = false;
                    }
                    filters.push(self.parse_indexer(c, scan)?);
                    scan = false;
                    self.i += 1;
                    part_start = self.i;
                    following_indexer = true;
                    following_dot = false;
                }
                ']' | ')' | ' ' => ended = true,
                '.' => {
                    if self.i > part_start {
                        filters.push(member(self.substring(part_start, self.i), scan));
                        scan = false;
                    }
                    if self.chars.get(self.i + 1) == Some(&'.') {
                        scan = true;
                        self.i += 1;
                    }
                    self.i += 1;
                    part_start = self.i;
                    following_indexer = false;
                    following_dot = true;
                }
                _ if query && matches!(c, '=' | '<' | '!' | '>' | '|' | '&') => ended = true,
                _ => {
                    if following_indexer {
                        return err(format!("Unexpected character following indexer: {c}"));
                    }
                    self.i += 1;
                }
            }
        }
        let at_end = self.i == self.chars.len();
        if self.i > part_start {
            filters.push(member(self.substring(part_start, self.i).trim_end().to_string(), scan));
        } else if following_dot && (at_end || query) {
            return err("Unexpected end while parsing path.");
        }
        Ok(at_end)
    }

    /// `ParseIndexer`: `i` is at the opening bracket and is left at the closing one.
    fn parse_indexer(&mut self, open: char, scan: bool) -> Result<Filter> {
        self.i += 1;
        let close = if open == '[' { ']' } else { ')' };
        self.ensure_length("Path ended with open indexer.")?;
        self.eat_whitespace();
        match self.at() {
            Some(q @ ('\'' | '"')) => self.parse_quoted_field(q, close, scan),
            Some('?') => self.parse_query(close, scan),
            _ => self.parse_array_indexer(close),
        }
    }

    fn parse_quoted_field(&mut self, quote: char, close: char, scan: bool) -> Result<Filter> {
        let mut fields = Vec::new();
        while self.i < self.chars.len() {
            let field = self.read_quoted_string(quote)?;
            self.eat_whitespace();
            self.ensure_length("Path ended with open indexer.")?;
            let c = self.chars[self.i];
            if c == close {
                return Ok(match (fields.is_empty(), scan) {
                    (true, false) => Filter::Field(Some(field)),
                    (true, true) => Filter::Scan(Some(field)),
                    (false, _) => {
                        fields.push(field);
                        if scan { Filter::ScanFields(fields) } else { Filter::Fields(fields) }
                    }
                });
            } else if c == ',' {
                self.i += 1;
                self.eat_whitespace();
                fields.push(field);
            } else {
                return err(format!("Unexpected character while parsing path indexer: {c}"));
            }
        }
        err("Path ended with open indexer.")
    }

    /// `i` is at the opening quote and is left after the closing one.
    fn read_quoted_string(&mut self, quote: char) -> Result<String> {
        let mut out = String::new();
        self.i += 1;
        while let Some(c) = self.at() {
            if c == '\\' && self.i + 1 < self.chars.len() {
                self.i += 1;
                let e = self.chars[self.i];
                out.push(match e {
                    'b' => '\u{8}',
                    't' => '\t',
                    'n' => '\n',
                    'f' => '\u{c}',
                    'r' => '\r',
                    '\\' | '"' | '\'' | '/' => e,
                    _ => return err(format!("Unknown escape character: \\{e}")),
                });
                self.i += 1;
            } else if c == quote {
                self.i += 1;
                return Ok(out);
            } else {
                self.i += 1;
                out.push(c);
            }
        }
        err("Path ended with an open string.")
    }

    fn parse_array_indexer(&mut self, close: char) -> Result<Filter> {
        let mut start = self.i;
        let mut end: Option<usize> = None;
        let mut indexes: Option<Vec<i64>> = None;
        let mut colons = 0;
        let (mut slice_start, mut slice_end, mut step) = (None, None, None);
        let int = |s: String| s.parse::<i32>().map(i64::from).map_err(|_| format!("Input string '{s}' was not in a correct format."));
        while let Some(c) = self.at() {
            if c == ' ' {
                end = Some(self.i);
                self.eat_whitespace();
                continue;
            }
            if c == close {
                let length = end.unwrap_or(self.i) - start;
                let text = self.substring(start, start + length);
                if let Some(mut indexes) = indexes {
                    if length == 0 {
                        return err("Array index expected.");
                    }
                    indexes.push(int(text)?);
                    return Ok(Filter::Indexes(indexes));
                } else if colons > 0 {
                    if length > 0 {
                        let n = int(text)?;
                        if colons == 1 { slice_end = Some(n) } else { step = Some(n) }
                    }
                    return Ok(Filter::Slice { start: slice_start, end: slice_end, step });
                } else {
                    if length == 0 {
                        return err("Array index expected.");
                    }
                    return Ok(Filter::Index(Some(int(text)?)));
                }
            } else if c == ',' {
                let length = end.unwrap_or(self.i) - start;
                if length == 0 {
                    return err("Array index expected.");
                }
                indexes.get_or_insert_with(Vec::new).push(int(self.substring(start, start + length))?);
                self.i += 1;
                self.eat_whitespace();
                start = self.i;
                end = None;
            } else if c == '*' {
                self.i += 1;
                self.ensure_length("Path ended with open indexer.")?;
                self.eat_whitespace();
                if self.at() != Some(close) {
                    return err(format!("Unexpected character while parsing path indexer: {c}"));
                }
                return Ok(Filter::Index(None));
            } else if c == ':' {
                let length = end.unwrap_or(self.i) - start;
                if length > 0 {
                    let n = int(self.substring(start, start + length))?;
                    match colons {
                        0 => slice_start = Some(n),
                        1 => slice_end = Some(n),
                        _ => step = Some(n),
                    }
                }
                colons += 1;
                self.i += 1;
                self.eat_whitespace();
                start = self.i;
                end = None;
            } else if !c.is_ascii_digit() && c != '-' {
                return err(format!("Unexpected character while parsing path indexer: {c}"));
            } else {
                if end.is_some() {
                    return err(format!("Unexpected character while parsing path indexer: {c}"));
                }
                self.i += 1;
            }
        }
        err("Path ended with open indexer.")
    }

    fn parse_query(&mut self, close: char, scan: bool) -> Result<Filter> {
        self.i += 1;
        self.ensure_length("Path ended with open indexer.")?;
        if self.at() != Some('(') {
            return err(format!("Unexpected character while parsing path indexer: {}", self.chars[self.i]));
        }
        self.i += 1;
        let expression = self.parse_expression()?;
        self.i += 1;
        self.ensure_length("Path ended with open indexer.")?;
        self.eat_whitespace();
        if self.at() != Some(close) {
            return err(format!("Unexpected character while parsing path indexer: {}", self.chars[self.i]));
        }
        Ok(if scan { Filter::QueryScan(expression) } else { Filter::Query(expression) })
    }

    fn unexpected(&self) -> String {
        match self.chars.get(self.i) {
            Some(c) => format!("Unexpected character while parsing path query: {c}"),
            None => "Path ended with open query.".into(),
        }
    }

    fn parse_side(&mut self) -> Result<Side> {
        self.eat_whitespace();
        self.ensure_length("Path ended with open query.")?;
        let side = match self.at() {
            Some(c @ ('$' | '@')) => {
                let mut filters = if c == '$' { vec![Filter::Root] } else { Vec::new() };
                self.i += 1;
                if self.parse_path(&mut filters, self.i, true)? {
                    return err("Path ended with open query.");
                }
                Side::Path(filters)
            }
            _ => Side::Value(self.parse_value()?.ok_or_else(|| self.unexpected())?),
        };
        self.eat_whitespace();
        self.ensure_length("Path ended with open query.")?;
        Ok(side)
    }

    /// `TryParseValue`: strings, numbers, `true`, `false`, `null` and `/regex/flags` (kept as a string, as there).
    fn parse_value(&mut self) -> Result<Option<Value>> {
        let c = self.chars[self.i];
        if c == '\'' || c == '"' {
            return Ok(Some(Value::String(self.read_quoted_string(c)?)));
        }
        if c.is_ascii_digit() || c == '-' {
            // Newtonsoft ends a number only at a space or `)`; any character that can't be part of one ends it here.
            let start = self.i;
            self.i += 1;
            while self.at().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-')) {
                self.i += 1;
            }
            let text = self.substring(start, self.i);
            let number = if text.contains(['.', 'E', 'e']) {
                text.parse::<f64>().ok().and_then(Number::from_f64)
            } else {
                text.parse::<i64>().ok().map(Number::from)
            };
            return Ok(number.map(Value::Number));
        }
        for (word, value) in [("true", Value::Bool(true)), ("false", Value::Bool(false)), ("null", Value::Null)] {
            if self.matches(word) {
                return Ok(Some(value));
            }
        }
        if c == '/' {
            let start = self.i;
            self.i += 1;
            while let Some(c) = self.at() {
                if c == '\\' && self.i + 1 < self.chars.len() {
                    self.i += 2;
                } else if c == '/' {
                    self.i += 1;
                    while self.at().is_some_and(char::is_alphabetic) {
                        self.i += 1;
                    }
                    return Ok(Some(Value::String(self.substring(start, self.i))));
                } else {
                    self.i += 1;
                }
            }
            return err("Path ended with an open regex.");
        }
        Ok(None)
    }

    fn parse_operator(&mut self) -> Result<Op> {
        if self.i + 1 >= self.chars.len() {
            return err("Path ended with open query.");
        }
        for (text, op) in [
            ("===", Op::StrictEquals),
            ("==", Op::Equals),
            ("=~", Op::RegexEquals),
            ("!==", Op::StrictNotEquals),
            ("!=", Op::NotEquals),
            ("<>", Op::NotEquals),
            ("<=", Op::LessThanOrEquals),
            ("<", Op::LessThan),
            (">=", Op::GreaterThanOrEquals),
            (">", Op::GreaterThan),
        ] {
            if self.matches(text) {
                return Ok(op);
            }
        }
        err("Could not read query operator.")
    }

    /// `ParseExpression`. Newtonsoft has no precedence: each change between `&&` and `||` nests the rest of the
    /// expression, so `a && b || c` is `a && (b || c)`.
    fn parse_expression(&mut self) -> Result<Expr> {
        // The chain of nested composites, outermost first: (is_and, operands).
        let mut chain: Vec<(bool, Vec<Expr>)> = Vec::new();
        while self.i < self.chars.len() {
            let left = self.parse_side()?;
            let (op, right) = if matches!(self.at(), Some(')' | '|' | '&')) {
                (Op::Exists, None)
            } else {
                let op = self.parse_operator()?;
                (op, Some(self.parse_side()?))
            };
            let expression = Expr::Compare { op, left, right };
            let is_and = match self.at() {
                Some(')') => {
                    let Some((is_and, mut operands)) = chain.pop() else {
                        return Ok(expression);
                    };
                    operands.push(expression);
                    let mut node = if is_and { Expr::And(operands) } else { Expr::Or(operands) };
                    while let Some((is_and, mut operands)) = chain.pop() {
                        operands.push(node);
                        node = if is_and { Expr::And(operands) } else { Expr::Or(operands) };
                    }
                    return Ok(node);
                }
                Some('&') if self.matches("&&") => true,
                Some('|') if self.matches("||") => false,
                Some('&' | '|') => return err(self.unexpected()),
                // Newtonsoft drops the comparison and reads on.
                _ => continue,
            };
            match chain.last_mut() {
                Some((last_is_and, operands)) if *last_is_and == is_and => operands.push(expression),
                _ => chain.push((is_and, vec![expression])),
            }
        }
        err("Path ended with open query.")
    }
}

fn evaluate<'v>(filters: &[Filter], root: &'v Value, current: Vec<&'v Value>) -> Result<Vec<&'v Value>> {
    let mut current = current;
    for filter in filters {
        current = apply(filter, root, current)?;
    }
    Ok(current)
}

fn index(items: &[Value], n: i64) -> Option<&Value> {
    let n = if n < 0 { items.len() as i64 + n } else { n };
    usize::try_from(n).ok().and_then(|n| items.get(n))
}

/// Every value under `value`, in document order (`..*` and the values `..name` looks at).
fn scan<'v>(value: &'v Value, name: Option<&[String]>, out: &mut Vec<&'v Value>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if name.is_none_or(|names| names.contains(key)) {
                    out.push(child);
                }
                scan(child, name, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                if name.is_none() {
                    out.push(child);
                }
                scan(child, name, out);
            }
        }
        _ => {}
    }
}

fn apply<'v>(filter: &Filter, root: &'v Value, current: Vec<&'v Value>) -> Result<Vec<&'v Value>> {
    let mut out = Vec::new();
    match filter {
        Filter::Root => out.push(root),
        Filter::Field(name) => {
            for t in current {
                if let Value::Object(map) = t {
                    match name {
                        Some(name) => out.extend(map.get(name)),
                        None => out.extend(map.values()),
                    }
                }
            }
        }
        Filter::Fields(names) => {
            for t in current {
                if let Value::Object(map) = t {
                    out.extend(names.iter().filter_map(|n| map.get(n)));
                }
            }
        }
        Filter::Scan(name) => {
            for t in current {
                match name {
                    None => {
                        out.push(t);
                        scan(t, None, &mut out);
                    }
                    Some(name) => scan(t, Some(std::slice::from_ref(name)), &mut out),
                }
            }
        }
        Filter::ScanFields(names) => {
            for t in current {
                scan(t, Some(names), &mut out);
            }
        }
        Filter::Index(n) => {
            for t in current {
                if let Value::Array(items) = t {
                    match n {
                        Some(n) => out.extend(index(items, *n)),
                        None => out.extend(items),
                    }
                }
            }
        }
        Filter::Indexes(ns) => {
            for t in current {
                if let Value::Array(items) = t {
                    out.extend(ns.iter().filter_map(|&n| index(items, n)));
                }
            }
        }
        Filter::Slice { start, end, step } => {
            if *step == Some(0) {
                return err("Step cannot be zero.");
            }
            for t in current {
                if let Value::Array(items) = t {
                    let count = items.len() as i64;
                    let step = step.unwrap_or(1);
                    let mut from = start.unwrap_or(if step > 0 { 0 } else { count - 1 });
                    let mut to = end.unwrap_or(if step > 0 { count } else { -1 });
                    if start.is_some_and(|s| s < 0) {
                        from += count;
                    }
                    if end.is_some_and(|e| e < 0) {
                        to += count;
                    }
                    if step > 0 {
                        from = from.max(0);
                    }
                    from = from.min(if step > 0 { count } else { count - 1 });
                    to = to.clamp(-1, count);
                    let valid = |i: i64| if step > 0 { i < to } else { i > to };
                    let mut i = from;
                    while valid(i) {
                        out.extend(usize::try_from(i).ok().and_then(|i| items.get(i)));
                        i += step;
                    }
                }
            }
        }
        Filter::Query(expression) => {
            // Newtonsoft runs the filter on each child token; an object's children are properties, which no
            // filter on `@` matches, so only array items can pass.
            for t in current {
                if let Value::Array(items) = t {
                    for item in items {
                        if is_match(expression, root, item)? {
                            out.push(item);
                        }
                    }
                }
            }
        }
        Filter::QueryScan(expression) => {
            for t in current {
                let mut all = vec![t];
                scan(t, None, &mut all);
                for value in all {
                    if is_match(expression, root, value)? {
                        out.push(value);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn side_values<'v>(side: &'v Side, root: &'v Value, t: &'v Value) -> Result<Vec<&'v Value>> {
    match side {
        Side::Value(value) => Ok(vec![value]),
        Side::Path(filters) => evaluate(filters, root, vec![t]),
    }
}

fn is_match(expression: &Expr, root: &Value, t: &Value) -> Result<bool> {
    match expression {
        Expr::And(items) => {
            for item in items {
                if !is_match(item, root, t)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Expr::Or(items) => {
            for item in items {
                if is_match(item, root, t)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Expr::Compare { op, left, right } => {
            let left = side_values(left, root, t)?;
            if *op == Op::Exists {
                return Ok(!left.is_empty());
            }
            if left.is_empty() {
                return Ok(false);
            }
            let right = match right {
                Some(right) => side_values(right, root, t)?,
                None => Vec::new(),
            };
            for l in &left {
                for r in &right {
                    if match_tokens(*op, l, r)? {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        }
    }
}

fn is_primitive(v: &Value) -> bool {
    !matches!(v, Value::Object(_) | Value::Array(_))
}

fn match_tokens(op: Op, left: &Value, right: &Value) -> Result<bool> {
    if !(is_primitive(left) && is_primitive(right)) {
        // Only values can be compared; `!=` against an object or array is always true.
        return Ok(op == Op::NotEquals);
    }
    Ok(match op {
        Op::Exists => true,
        Op::Equals => equals(left, right, false),
        Op::NotEquals => !equals(left, right, false),
        Op::StrictEquals => equals(left, right, true),
        Op::StrictNotEquals => !equals(left, right, true),
        Op::RegexEquals => regex_equals(left, right)?,
        Op::LessThan => compare(left, right)?.is_lt(),
        Op::LessThanOrEquals => compare(left, right)?.is_le(),
        Op::GreaterThan => compare(left, right)?.is_gt(),
        Op::GreaterThanOrEquals => compare(left, right)?.is_ge(),
    })
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Null,
    Bool,
    Integer,
    Float,
    String,
}

fn kind(v: &Value) -> Kind {
    match v {
        Value::Null => Kind::Null,
        Value::Bool(_) => Kind::Bool,
        Value::Number(n) if n.is_f64() => Kind::Float,
        Value::Number(_) => Kind::Integer,
        _ => Kind::String,
    }
}

/// `EqualsWithStringCoercion` (and `EqualsWithStrictMatch` when `strict`). Strings never equal numbers here; the
/// coercion in Newtonsoft is for dates, GUIDs and URIs. Newtonsoft reads ISO date strings as dates; this parser keeps
/// them as the strings they are.
fn equals(a: &Value, b: &Value, _strict: bool) -> bool {
    let (ka, kb) = (kind(a), kind(b));
    let numeric = |k| matches!(k, Kind::Integer | Kind::Float);
    if ka == kb || (numeric(ka) && numeric(kb)) {
        compare_as(ka, a, b).is_ok_and(Ordering::is_eq)
    } else {
        false
    }
}

/// `JValue.CompareTo`: by the left value's type, or the right one's when the left is a string of another type.
fn compare(a: &Value, b: &Value) -> Result<Ordering> {
    let kind = if kind(a) == Kind::String && kind(b) != Kind::String { kind(b) } else { kind(a) };
    compare_as(kind, a, b)
}

fn as_f64(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s.trim().parse().map_err(|_| format!("Input string '{s}' was not in a correct format.")),
        _ => err("Object must implement IConvertible."),
    }
}

/// `JValue.Compare`.
fn compare_as(kind: Kind, a: &Value, b: &Value) -> Result<Ordering> {
    match (a, b) {
        (Value::Null, Value::Null) => return Ok(Ordering::Equal),
        (_, Value::Null) => return Ok(Ordering::Greater),
        (Value::Null, _) => return Ok(Ordering::Less),
        _ => {}
    }
    match kind {
        Kind::Null => Ok(Ordering::Equal),
        Kind::Integer | Kind::Float => {
            // Integers compare as integers (`Convert.ToInt64`, so `'1.5'` is an error), unless either side is a double.
            let is_double = |v: &Value| matches!(v, Value::Number(n) if n.is_f64());
            if kind == Kind::Integer && !is_double(a) && !is_double(b) {
                let int = |v: &Value| -> Result<i128> {
                    match v {
                        Value::Number(n) => Ok(n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)).unwrap_or_default()),
                        Value::Bool(b) => Ok(i128::from(*b)),
                        Value::String(s) => s.trim().parse::<i64>().map(i128::from).map_err(|_| format!("Input string '{s}' was not in a correct format.")),
                        _ => err("Object must implement IConvertible."),
                    }
                };
                return Ok(int(a)?.cmp(&int(b)?));
            }
            let (x, y) = (as_f64(a)?, as_f64(b)?);
            // `MathUtils.ApproxEquals`.
            let tolerance = (x.abs() + y.abs() + 10.0) * f64::EPSILON;
            if x == y || (x - y).abs() < tolerance {
                Ok(Ordering::Equal)
            } else {
                Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal))
            }
        }
        Kind::String => Ok(to_string(a).cmp(&to_string(b))),
        Kind::Bool => {
            let truth = |v: &Value| match v {
                Value::Bool(b) => Ok(*b),
                Value::Number(n) => Ok(n.as_f64().is_some_and(|f| f != 0.0)),
                Value::String(s) if s.trim().eq_ignore_ascii_case("true") => Ok(true),
                Value::String(s) if s.trim().eq_ignore_ascii_case("false") => Ok(false),
                _ => err("String was not recognized as a valid Boolean."),
            };
            Ok(truth(a)?.cmp(&truth(b)?))
        }
    }
}

/// `=~ /pattern/flags`, with Newtonsoft's flags: `i`, `m`, `s`, and `x` for explicit capture.
fn regex_equals(input: &Value, pattern: &Value) -> Result<bool> {
    let (Value::String(input), Value::String(pattern)) = (input, pattern) else {
        return Ok(false);
    };
    let delimiter = pattern.rfind('/').filter(|&d| d > 0).ok_or_else(|| format!("'{pattern}' is not a /regex/"))?;
    // Newtonsoft skips the first character whatever it is (`'é/'` is a quoted string, not a `/regex/`).
    let first = pattern.chars().next().map_or(0, char::len_utf8);
    let (text, flags) = (pattern.get(first..delimiter).unwrap_or(""), &pattern[delimiter + 1..]);
    let options = super::dotnet_regex::Options {
        ignore_case: flags.contains('i'),
        multiline: flags.contains('m'),
        singleline: flags.contains('s'),
        explicit_capture: flags.contains('x'),
    };
    super::dotnet_regex::DotNetRegex::with_options(text, options)?.is_match(input)
}

/// `SelectToken(path)` with the `$.` that `CustomUploaderFunctionJson` adds: one token, none, or an error when the
/// path doesn't parse or matches more than one token.
pub fn select<'v>(value: &'v Value, path: &str) -> Result<Option<&'v Value>> {
    let path = path.trim();
    let path = if path.starts_with("$.") || path.starts_with("$[") { path.to_string() } else { format!("$.{path}") };
    let filters = Parser { chars: path.chars().collect(), i: 0 }.parse_main().map_err(|e| format!("JSON path '{path}': {e}"))?;
    let mut found = evaluate(&filters, value, vec![value]).map_err(|e| format!("JSON path '{path}': {e}"))?;
    if found.len() > 1 {
        return err(format!("JSON path '{path}': Path returned multiple tokens."));
    }
    Ok(found.pop())
}

/// `(string)JToken`: strings as they are, other values as .NET writes them (`True`, numbers, JSON for objects).
pub fn to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (None, None, Some(f)) => dotnet_double(f),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

/// `double.ToString(CultureInfo.InvariantCulture)`: the shortest digits that read back, `1` for `1.0`, and
/// `1E+17` or `1E-05` outside 1e-4 to 1e17 (`R` formatting: 17 digits before the point, 3 zeros after it).
fn dotnet_double(f: f64) -> String {
    let scientific = format!("{f:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if f != 0.0 && !(-4..17).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{mantissa}E{sign}{:02}", exponent.abs())
    } else {
        format!("{f}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(json: &str, path: &str) -> Result<Option<String>> {
        let v: Value = serde_json::from_str(json).unwrap();
        select(&v, path).map(|o| o.map(to_string))
    }

    #[test]
    fn paths() {
        let json = r#"{"a":{"b c":[1,{"d":"x"}]},"e":[{"f":{"g":"deep"}}]}"#;
        assert_eq!(get(json, "$.a['b c'][1].d").unwrap().as_deref(), Some("x"));
        assert_eq!(get(json, "$..g").unwrap().as_deref(), Some("deep"));
        assert_eq!(get(json, "a['b c'][-2]").unwrap().as_deref(), Some("1"));
        assert_eq!(get(json, "a.z").unwrap(), None);
    }

    #[test]
    fn bad_numbers_at_the_end_are_errors() {
        let json = r#"{"a":[{"n":1}]}"#;
        for path in ["a[?(@.n == 1x", "a[?(@.n == 1.2.3", "a[?(@.n == -", "a[?(@.n == 99999999999999999999999"] {
            assert!(get(json, path).is_err(), "{path}");
        }
        assert!(get(json, "a[?(@.n > '1.5')].n").is_err());
        assert_eq!(get(json, "a[?(@.n < '2')].n").unwrap().as_deref(), Some("1"));
        assert!(get(r#"{"a":[{"n":"5.5"}]}"#, "a[?(@.n > 5)].n").is_err());
    }

    #[test]
    fn regex_filter_on_a_quoted_value() {
        let json = r#"{"a":[{"n":"x"}]}"#;
        assert_eq!(get(json, "a[?(@.n =~ 'éx/')].n").unwrap().as_deref(), Some("x"));
        assert!(get(json, "a[?(@.n =~ 'x')].n").is_err());
    }

    #[test]
    fn doubles_as_dotnet_writes_them() {
        for (json, text) in [("1.0", "1"), ("99.95", "99.95"), ("-0.5", "-0.5"), ("1e14", "100000000000000"), ("1e16", "10000000000000000"), ("1e17", "1E+17"),
            ("1.2345678901234568e17", "1.2345678901234568E+17"), ("0.0001", "0.0001"), ("0.00001", "1E-05"), ("-2.5e-7", "-2.5E-07"),
            ("0.0", "0"), ("12345678901234567890", "12345678901234567890"), ("1e300", "1E+300"), ("5e-324", "5E-324"),
            ("123456789012345.6", "123456789012345.6"), ("1.5e-4", "0.00015")]
        {
            assert_eq!(to_string(&serde_json::from_str(json).unwrap()), text, "{json}");
        }
    }
}
