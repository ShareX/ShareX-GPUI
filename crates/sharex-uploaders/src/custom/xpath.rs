//! The XPath subset custom uploaders use (`XPathNavigator.SelectSingleNode`): absolute and relative paths of
//! element names, `//name`, `*`, `@attribute` and `text()`, with the predicates `[n]`, `[last()]`,
//! `[@attribute='value']` and `[child='value']`. Another predicate is an error, not a wrong value.

use roxmltree::{Document, Node};

enum Step {
    Child(String, Vec<Predicate>),
    Descendant(String, Vec<Predicate>),
    /// What `//` before an attribute or a text selects from.
    SelfAndDescendants,
    Attribute(String),
    Text,
}

enum Predicate {
    Position(usize),
    Last,
    Attribute(String, String),
    Child(String, String),
}

impl Predicate {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "last()" {
            return Some(Self::Last);
        }
        if let Ok(position) = text.parse() {
            return Some(Self::Position(position));
        }
        let (name, value) = text.split_once('=')?;
        let (name, value) = (name.trim(), value.trim());
        let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let value = value[1..].strip_suffix(quote).filter(|v| !v.contains(quote))?;
        let (attribute, name) = name.strip_prefix('@').map_or((false, name), |n| (true, n));
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) {
            return None;
        }
        Some(if attribute { Self::Attribute(name.into(), value.into()) } else { Self::Child(name.into(), value.into()) })
    }

    /// Keeps the nodes the predicate is true for. Positions count from 1 among `nodes`, the children of one parent.
    fn keep<'a, 'i>(&self, nodes: Vec<Node<'a, 'i>>) -> Vec<Node<'a, 'i>> {
        match self {
            Self::Position(position) => position.checked_sub(1).and_then(|at| nodes.get(at).copied()).into_iter().collect(),
            Self::Last => nodes.last().copied().into_iter().collect(),
            Self::Attribute(name, value) => nodes.into_iter().filter(|n| n.attribute(name.as_str()) == Some(value)).collect(),
            Self::Child(name, value) => nodes.into_iter().filter(|n| n.children().any(|c| matches(&c, name) && string_value(&c) == *value)).collect(),
        }
    }
}

/// Where the step at the start of `path` ends: at a `/` outside predicates.
fn step_end(path: &str) -> usize {
    let mut depth = 0;
    let mut quote = None;
    for (at, c) in path.char_indices() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') if depth > 0 => quote = Some(c),
            (None, '[') => depth += 1,
            (None, ']') => depth -= 1,
            (None, '/') if depth <= 0 => return at,
            _ => {}
        }
    }
    path.len()
}

/// The predicates in `[…][…]`, or `None` when one is not supported.
fn parse_predicates(mut text: &str) -> Option<Vec<Predicate>> {
    let mut predicates = Vec::new();
    while !text.is_empty() {
        let inner = text.strip_prefix('[')?;
        let mut quote = None;
        let end = inner.char_indices().find_map(|(at, c)| match quote {
            Some(q) => {
                if q == c {
                    quote = None;
                }
                None
            }
            None if matches!(c, '\'' | '"') => {
                quote = Some(c);
                None
            }
            None => (c == ']').then_some(at),
        })?;
        predicates.push(Predicate::parse(&inner[..end])?);
        text = inner[end + 1..].trim_start();
    }
    Some(predicates)
}

fn parse(path: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    let mut rest = path.trim();
    let mut descendant = false;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("//") {
            descendant = true;
            rest = r;
            continue;
        }
        if let Some(r) = rest.strip_prefix('/') {
            rest = r;
            continue;
        }
        let end = step_end(rest);
        let part = &rest[..end];
        rest = &rest[end..];
        if let Some(a) = part.strip_prefix('@') {
            if descendant {
                steps.push(Step::SelfAndDescendants);
            }
            steps.push(Step::Attribute(a.to_string()));
        } else if part == "text()" {
            if descendant {
                steps.push(Step::SelfAndDescendants);
            }
            steps.push(Step::Text);
        } else {
            let (name, predicates) = part.split_at(part.find('[').unwrap_or(part.len()));
            let predicates = parse_predicates(predicates).ok_or_else(|| format!("XPath: {path}"))?;
            let name = name.trim().to_string();
            steps.push(if descendant { Step::Descendant(name, predicates) } else { Step::Child(name, predicates) });
        }
        descendant = false;
    }
    Ok(steps)
}

fn matches(node: &Node, name: &str) -> bool {
    node.is_element() && (name == "*" || node.tag_name().name() == name)
}

fn string_value(node: &Node) -> String {
    node.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
}

/// The children of `parent` a step selects.
fn children<'a, 'i>(parent: &Node<'a, 'i>, name: &str, predicates: &[Predicate]) -> Vec<Node<'a, 'i>> {
    let named = parent.children().filter(|c| matches(c, name)).collect();
    predicates.iter().fold(named, |nodes, predicate| predicate.keep(nodes))
}

/// The string value of the first node the path selects.
pub fn select(xml: &str, path: &str) -> Result<Option<String>, String> {
    let doc = Document::parse(xml).map_err(|e| format!("XML: {e}"))?;
    let mut nodes: Vec<Node> = vec![doc.root()];
    for step in parse(path)? {
        match step {
            Step::Child(name, predicates) => nodes = nodes.iter().flat_map(|n| children(n, &name, &predicates)).collect(),
            Step::Descendant(name, predicates) => {
                // `//name[1]` is every `name` that is the first one of its parent.
                nodes = nodes.iter().flat_map(|n| n.descendants()).flat_map(|parent| children(&parent, &name, &predicates)).collect();
                nodes.sort_by_key(|n| n.id().get_usize());
                nodes.dedup_by_key(|n| n.id());
            }
            Step::SelfAndDescendants => {
                nodes = nodes.iter().flat_map(|n| n.descendants()).collect();
                nodes.sort_by_key(|n| n.id().get_usize());
                nodes.dedup_by_key(|n| n.id());
            }
            // The first one the path selects, which an earlier element need not have.
            Step::Attribute(a) => return Ok(nodes.iter().find_map(|n| n.attribute(a.as_str())).map(str::to_string)),
            Step::Text => {
                let text = |n: &Node| -> String { n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect() };
                return Ok(nodes.iter().find(|n| n.children().any(|c| c.is_text())).map(text));
            }
        }
    }
    Ok(nodes.first().map(string_value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let xml = r#"<r><f id="1"><u>a</u></f><f id="2"><u>b</u></f></r>"#;
        assert_eq!(select(xml, "/r/f[2]/u").unwrap(), Some("b".into()));
        assert_eq!(select(xml, "//u").unwrap(), Some("a".into()));
        assert_eq!(select(xml, "/r/f[2]/@id").unwrap(), Some("2".into()));
        assert_eq!(select(xml, "/r/x").unwrap(), None);
        // The first attribute or text the path selects, not the first element's.
        let xml = r#"<r><file/><file url="u">t</file></r>"#;
        assert_eq!(select(xml, "//file/@url").unwrap(), Some("u".into()));
        assert_eq!(select(xml, "//@url").unwrap(), Some("u".into()));
        assert_eq!(select(xml, "//file/text()").unwrap(), Some("t".into()));
        assert_eq!(select(xml, "//text()").unwrap(), Some("t".into()));
    }
    #[test]
    fn predicates() {
        let xml = r#"<r><f id="1"><u>a</u></f><f id="2/3"><u>b</u><n>x</n></f><g><f><u>c</u></f><f><u>d</u></f></g></r>"#;
        let get = |path: &str| select(xml, path).unwrap();
        assert_eq!(get("/r/f[@id='2/3']/u"), Some("b".into()));
        assert_eq!(get("/r/f[@id=\"1\"]/u"), Some("a".into()));
        assert_eq!(get("/r/f[last()]/u"), Some("b".into()));
        assert_eq!(get("/r/f[n='x']/u"), Some("b".into()));
        assert_eq!(get("/r/f[n='x'][1]/u"), Some("b".into()));
        assert_eq!(get("/r/f[@id='4']/u"), None);
        assert_eq!(get("/r/f[0]/u"), None);
        // The second `f` of its parent, not of the document.
        assert_eq!(get("//g/f[2]/u"), Some("d".into()));
        assert_eq!(get("//f[3]"), None);
        assert_eq!(get("//f[last()]/u"), Some("b".into()));
        // What is not supported is an error, not another node's value.
        for path in ["/r/f[position()>1]/u", "/r/f[contains(@id, '2')]/u", "/r/f[", "/r/f[@id]/u"] {
            assert!(select(xml, path).is_err(), "{path}");
        }
    }
}
