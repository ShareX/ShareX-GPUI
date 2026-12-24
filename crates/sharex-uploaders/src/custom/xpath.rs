//! XPath 1.0 as custom uploaders use it (`XPathDocument` and `XPathNavigator.SelectSingleNode`): the string value of the
//! first node a path selects. As there, white space between elements is not part of the document. Unlike there, an
//! element's name matches in any namespace, because an uploader has no way to name one.

use roxmltree::{Document, Node, NodeType, ParsingOptions};
use std::cmp::Ordering;

/// How deep an expression may nest, so that one from an imported uploader cannot overflow the stack.
const MAX_DEPTH: usize = 50;
/// How many operators an expression may have: `1+1+1` nests as deep as it is long.
const MAX_OPERATORS: usize = 200;

/// A node of the document: one of the parser's, or the attribute of it with that index.
#[derive(Clone, Copy, PartialEq)]
struct Item<'a, 'i> {
    node: Node<'a, 'i>,
    attribute: Option<usize>,
}

enum Value<'a, 'i> {
    Items(Vec<Item<'a, 'i>>),
    Text(String),
    Number(f64),
    Bool(bool),
}

#[derive(Clone, Copy, PartialEq)]
enum Operator {
    Or,
    And,
    Equal,
    NotEqual,
    LessOrEqual,
    Less,
    GreaterOrEqual,
    Greater,
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Union,
}

/// The binary operators from the loosest to the tightest. A `-` before an operand comes between the last two.
const OPERATORS: [&[(&str, Operator)]; 7] = [
    &[("or", Operator::Or)],
    &[("and", Operator::And)],
    &[("=", Operator::Equal), ("!=", Operator::NotEqual)],
    &[("<=", Operator::LessOrEqual), ("<", Operator::Less), (">=", Operator::GreaterOrEqual), (">", Operator::Greater)],
    &[("+", Operator::Add), ("-", Operator::Subtract)],
    &[("*", Operator::Multiply), ("div", Operator::Divide), ("mod", Operator::Modulo)],
    &[("|", Operator::Union)],
];
const UNION: usize = OPERATORS.len() - 1;

enum Expr {
    Binary(Operator, Box<Expr>, Box<Expr>),
    Negate(Box<Expr>),
    Text(String),
    Number(f64),
    Call(Function, Vec<Expr>),
    /// The items the predicates are true for, counted in document order.
    Filter(Box<Expr>, Vec<Expr>),
    Path(Start, Vec<Step>),
}

enum Start {
    Root,
    Context,
    Expr(Box<Expr>),
}

struct Step {
    axis: Axis,
    test: Test,
    predicates: Vec<Expr>,
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Ancestor,
    AncestorOrSelf,
    Attribute,
    Child,
    Descendant,
    DescendantOrSelf,
    Following,
    FollowingSibling,
    Parent,
    Preceding,
    PrecedingSibling,
    Itself,
}

const AXES: [(&str, Axis); 12] = [
    ("ancestor", Axis::Ancestor),
    ("ancestor-or-self", Axis::AncestorOrSelf),
    ("attribute", Axis::Attribute),
    ("child", Axis::Child),
    ("descendant", Axis::Descendant),
    ("descendant-or-self", Axis::DescendantOrSelf),
    ("following", Axis::Following),
    ("following-sibling", Axis::FollowingSibling),
    ("parent", Axis::Parent),
    ("preceding", Axis::Preceding),
    ("preceding-sibling", Axis::PrecedingSibling),
    ("self", Axis::Itself),
];

enum Test {
    /// `*`: an element, or an attribute on that axis.
    AnyName,
    Name(String),
    AnyNode,
    Text,
    Comment,
    ProcessingInstruction(Option<String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Function {
    Last,
    Position,
    Count,
    LocalName,
    NamespaceUri,
    Name,
    String,
    Concat,
    StartsWith,
    Contains,
    SubstringBefore,
    SubstringAfter,
    Substring,
    StringLength,
    NormalizeSpace,
    Translate,
    Boolean,
    Not,
    True,
    False,
    Number,
    Sum,
    Floor,
    Ceiling,
    Round,
}

/// The functions with the fewest and the most arguments they take.
const FUNCTIONS: [(&str, Function, usize, usize); 25] = [
    ("last", Function::Last, 0, 0),
    ("position", Function::Position, 0, 0),
    ("count", Function::Count, 1, 1),
    ("local-name", Function::LocalName, 0, 1),
    ("namespace-uri", Function::NamespaceUri, 0, 1),
    ("name", Function::Name, 0, 1),
    ("string", Function::String, 0, 1),
    ("concat", Function::Concat, 2, usize::MAX),
    ("starts-with", Function::StartsWith, 2, 2),
    ("contains", Function::Contains, 2, 2),
    ("substring-before", Function::SubstringBefore, 2, 2),
    ("substring-after", Function::SubstringAfter, 2, 2),
    ("substring", Function::Substring, 2, 3),
    ("string-length", Function::StringLength, 0, 1),
    ("normalize-space", Function::NormalizeSpace, 0, 1),
    ("translate", Function::Translate, 3, 3),
    ("boolean", Function::Boolean, 1, 1),
    ("not", Function::Not, 1, 1),
    ("true", Function::True, 0, 0),
    ("false", Function::False, 0, 0),
    ("number", Function::Number, 0, 1),
    ("sum", Function::Sum, 1, 1),
    ("floor", Function::Floor, 1, 1),
    ("ceiling", Function::Ceiling, 1, 1),
    ("round", Function::Round, 1, 1),
];

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// Reads an expression. Every reader skips the white space before what it looks for, and gives `None` when the
/// expression is not valid there.
struct Parser<'p> {
    rest: &'p str,
    depth: usize,
    operators: usize,
}

impl<'p> Parser<'p> {
    fn eat(&mut self, token: &str) -> bool {
        let rest = self.rest.trim_start().strip_prefix(token);
        // A word is the whole name: `order` does not start with the operator `or`.
        let rest = rest.filter(|r| !token.ends_with(is_name_char) || token == "-" || token == "." || !r.starts_with(is_name_char));
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn name(&mut self) -> Option<&'p str> {
        let text = self.rest.trim_start();
        let (name, rest) = text.split_at(text.find(|c| !is_name_char(c)).unwrap_or(text.len()));
        if !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            return None;
        }
        self.rest = rest;
        Some(name)
    }

    /// Whether the next thing is a name with `(` behind it that is not a node test such as `text()`.
    fn at_function(&self) -> bool {
        let mut ahead = Parser { rest: self.rest, depth: 0, operators: 0 };
        ahead.name().is_some_and(|name| !matches!(name, "node" | "text" | "comment" | "processing-instruction")) && ahead.eat("(")
    }

    fn literal(&mut self) -> Option<String> {
        let text = self.rest.trim_start();
        let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let (value, rest) = text[1..].split_once(quote)?;
        self.rest = rest;
        Some(value.to_string())
    }

    fn expr(&mut self) -> Option<Expr> {
        self.binary(0)
    }

    /// An expression with the operators of `OPERATORS[level]` and the tighter ones.
    fn binary(&mut self, level: usize) -> Option<Expr> {
        let Some(operators) = OPERATORS.get(level) else { return self.path() };
        if level == UNION && self.eat("-") {
            return self.nested(|p| Some(Expr::Negate(Box::new(p.binary(UNION)?))));
        }
        let mut left = self.binary(level + 1)?;
        while let Some((_, operator)) = operators.iter().find(|(token, _)| self.eat(token)) {
            self.operators += 1;
            if self.operators > MAX_OPERATORS {
                return None;
            }
            left = Expr::Binary(*operator, Box::new(left), Box::new(self.binary(level + 1)?));
        }
        Some(left)
    }

    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        self.depth += 1;
        let value = if self.depth > MAX_DEPTH { None } else { read(self) };
        self.depth -= 1;
        value
    }

    fn predicates(&mut self) -> Option<Vec<Expr>> {
        let mut predicates = Vec::new();
        while self.eat("[") {
            predicates.push(self.nested(Self::expr)?);
            if !self.eat("]") {
                return None;
            }
        }
        Some(predicates)
    }

    fn path(&mut self) -> Option<Expr> {
        let text = self.rest.trim_start();
        let number = text.trim_start_matches('.').starts_with(|c: char| c.is_ascii_digit()) && !text.starts_with("..");
        if text.starts_with(['(', '\'', '"']) || number || self.at_function() {
            let mut value = self.primary()?;
            let predicates = self.predicates()?;
            if !predicates.is_empty() {
                value = Expr::Filter(Box::new(value), predicates);
            }
            let steps = self.steps()?;
            return Some(if steps.is_empty() { value } else { Expr::Path(Start::Expr(Box::new(value)), steps) });
        }
        if let Some(root) = text.strip_prefix('/') {
            // Just `/` is the document.
            if !root.trim_start().starts_with(|c: char| is_name_char(c) || matches!(c, '/' | '@' | '*')) {
                self.rest = root;
                return Some(Expr::Path(Start::Root, Vec::new()));
            }
            return Some(Expr::Path(Start::Root, self.steps()?));
        }
        let mut steps = vec![self.step()?];
        steps.append(&mut self.steps()?);
        Some(Expr::Path(Start::Context, steps))
    }

    fn primary(&mut self) -> Option<Expr> {
        if self.eat("(") {
            let value = self.nested(Self::expr)?;
            return self.eat(")").then_some(value);
        }
        if let Some(text) = self.literal() {
            return Some(Expr::Text(text));
        }
        let Some(name) = self.name() else {
            let text = self.rest.trim_start();
            let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
            self.rest = &text[end..];
            return text[..end].parse().ok().map(Expr::Number);
        };
        let (_, function, fewest, most) = FUNCTIONS.iter().find(|f| f.0 == name)?;
        self.eat("(");
        let mut arguments = Vec::new();
        if !self.eat(")") {
            loop {
                arguments.push(self.nested(Self::expr)?);
                if self.eat(")") {
                    break;
                }
                if !self.eat(",") {
                    return None;
                }
            }
        }
        (*fewest..=*most).contains(&arguments.len()).then_some(Expr::Call(*function, arguments))
    }

    /// The steps that start with `/` or `//`.
    fn steps(&mut self) -> Option<Vec<Step>> {
        let mut steps = Vec::new();
        loop {
            if self.eat("//") {
                steps.push(Step { axis: Axis::DescendantOrSelf, test: Test::AnyNode, predicates: Vec::new() });
            } else if !self.eat("/") {
                return Some(steps);
            }
            steps.push(self.step()?);
        }
    }

    fn step(&mut self) -> Option<Step> {
        for (token, axis) in [("..", Axis::Parent), (".", Axis::Itself)] {
            if self.eat(token) {
                return Some(Step { axis, test: Test::AnyNode, predicates: Vec::new() });
            }
        }
        let mut axis = if self.eat("@") { Axis::Attribute } else { Axis::Child };
        let mut test = self.test()?;
        if axis == Axis::Child && self.eat("::") {
            let Test::Name(name) = test else { return None };
            axis = AXES.iter().find(|a| a.0 == name)?.1;
            test = self.test()?;
        }
        Some(Step { axis, test, predicates: self.predicates()? })
    }

    fn test(&mut self) -> Option<Test> {
        if self.eat("*") {
            return Some(Test::AnyName);
        }
        let name = self.name()?;
        if !self.eat("(") {
            return Some(Test::Name(name.to_string()));
        }
        let test = match name {
            "node" => Test::AnyNode,
            "text" => Test::Text,
            "comment" => Test::Comment,
            "processing-instruction" => Test::ProcessingInstruction(self.literal()),
            _ => return None,
        };
        self.eat(")").then_some(test)
    }
}

fn parse(path: &str) -> Option<Expr> {
    let mut parser = Parser { rest: path, depth: 0, operators: 0 };
    let expr = parser.expr()?;
    parser.rest.trim().is_empty().then_some(expr)
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

/// Whether the node is part of the document: white space alone is not, unless it is in a CDATA section or an element
/// keeps it with `xml:space`.
fn is_visible(node: &Node) -> bool {
    if !node.is_text() || !node.text().unwrap_or_default().chars().all(is_space) {
        return true;
    }
    let space = node.ancestors().find_map(|a| a.attribute(("http://www.w3.org/XML/1998/namespace", "space")));
    space == Some("preserve") || node.document().input_text().get(node.range()).is_some_and(|source| source.contains("<![CDATA["))
}

impl<'a, 'i> Item<'a, 'i> {
    fn new(node: Node<'a, 'i>) -> Self {
        Self { node, attribute: None }
    }

    /// The document order: an element, its attributes, its children.
    fn order(&self) -> (usize, usize) {
        (self.node.id().get_usize(), self.attribute.map_or(0, |a| a + 1))
    }

    fn attribute(&self) -> Option<roxmltree::Attribute<'a, 'i>> {
        self.node.attributes().nth(self.attribute?)
    }

    fn text(&self) -> String {
        if let Some(attribute) = self.attribute() {
            return attribute.value().to_string();
        }
        match self.node.node_type() {
            NodeType::PI => self.node.pi().and_then(|pi| pi.value).unwrap_or_default().to_string(),
            NodeType::Comment | NodeType::Text => self.node.text().unwrap_or_default().to_string(),
            NodeType::Root | NodeType::Element => {
                self.node.descendants().filter(|n| n.is_text() && is_visible(n)).filter_map(|n| n.text()).collect()
            }
        }
    }

    /// The name without its prefix, and the namespace.
    fn name(&self) -> (&'a str, Option<&'a str>) {
        match self.attribute() {
            Some(attribute) => (attribute.name(), attribute.namespace()),
            None if self.node.is_pi() => (self.node.pi().map_or("", |pi| pi.target), None),
            None => (self.node.tag_name().name(), self.node.tag_name().namespace()),
        }
    }

    /// The items on an axis, the nearest first.
    fn axis(&self, axis: Axis) -> Vec<Self> {
        let node = self.node;
        // An attribute has no children and no siblings; what follows it is what its element holds and what follows that.
        let own = self.attribute.is_none();
        let ancestors = |from: Option<Node<'a, 'i>>| from.into_iter().flat_map(|n| n.ancestors());
        let nodes: Vec<Node> = match axis {
            Axis::Attribute if own => return (0..node.attributes().len()).map(|a| Self { node, attribute: Some(a) }).collect(),
            Axis::Itself => return vec![*self],
            Axis::DescendantOrSelf if !own => return vec![*self],
            Axis::AncestorOrSelf => return std::iter::once(*self).chain(self.axis(Axis::Ancestor)).collect(),
            Axis::Ancestor => ancestors(if own { node.parent() } else { Some(node) }).collect(),
            Axis::Parent => if own { node.parent() } else { Some(node) }.into_iter().collect(),
            Axis::Child if own => node.children().collect(),
            Axis::Descendant if own => node.descendants().skip(1).collect(),
            Axis::DescendantOrSelf => node.descendants().collect(),
            Axis::FollowingSibling if own => node.next_siblings().skip(1).collect(),
            Axis::PrecedingSibling if own => node.prev_siblings().skip(1).collect(),
            Axis::Following => {
                let inside = node.descendants().skip(1).filter(|_| !own);
                inside.chain(ancestors(Some(node)).flat_map(|n| n.next_siblings().skip(1)).flat_map(|n| n.descendants())).collect()
            }
            Axis::Preceding => {
                let siblings = ancestors(Some(node)).flat_map(|n| n.prev_siblings().skip(1));
                siblings.flat_map(|n| n.descendants().collect::<Vec<_>>().into_iter().rev()).collect()
            }
            Axis::Attribute | Axis::Child | Axis::Descendant | Axis::FollowingSibling | Axis::PrecedingSibling => Vec::new(),
        };
        nodes.into_iter().filter(is_visible).map(Self::new).collect()
    }

    fn matches(&self, axis: Axis, test: &Test) -> bool {
        // The names on an axis are its elements', or on the attribute axis its attributes'.
        let named = if axis == Axis::Attribute { self.attribute.is_some() } else { self.attribute.is_none() && self.node.is_element() };
        match test {
            Test::AnyNode => true,
            Test::AnyName => named,
            Test::Name(name) => named && self.name().0 == name && (self.attribute.is_none() || self.name().1.is_none()),
            Test::Text => self.attribute.is_none() && self.node.is_text(),
            Test::Comment => self.attribute.is_none() && self.node.is_comment(),
            Test::ProcessingInstruction(target) => {
                self.attribute.is_none() && self.node.is_pi() && target.as_ref().is_none_or(|t| self.name().0 == t)
            }
        }
    }
}

fn to_number(text: &str) -> f64 {
    let text = text.trim_matches(is_space);
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.chars().all(|c| c.is_ascii_digit() || c == '.') { text.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

/// `round()`: a half goes up.
fn round(number: f64) -> f64 {
    (number + 0.5).floor()
}

impl<'a, 'i> Value<'a, 'i> {
    fn text(&self) -> String {
        match self {
            Self::Items(items) => items.first().map(Item::text).unwrap_or_default(),
            Self::Text(text) => text.clone(),
            Self::Number(number) if number.is_infinite() => if *number > 0.0 { "Infinity" } else { "-Infinity" }.into(),
            // No `-0`.
            Self::Number(number) => (number + 0.0).to_string(),
            Self::Bool(value) => value.to_string(),
        }
    }

    fn number(&self) -> f64 {
        match self {
            Self::Number(number) => *number,
            Self::Bool(value) => f64::from(u8::from(*value)),
            _ => to_number(&self.text()),
        }
    }

    fn bool(&self) -> bool {
        match self {
            Self::Items(items) => !items.is_empty(),
            Self::Text(text) => !text.is_empty(),
            Self::Number(number) => *number != 0.0 && !number.is_nan(),
            Self::Bool(value) => *value,
        }
    }

    fn items(self) -> Result<Vec<Item<'a, 'i>>, String> {
        if let Self::Items(items) = self { Ok(items) } else { Err("a set of nodes is expected".into()) }
    }

    /// Nodes are equal to, or less than, a value when one of them is.
    fn compare(&self, operator: Operator, other: &Self) -> bool {
        match (self, other) {
            (Self::Items(items), Self::Bool(_)) => Self::Bool(!items.is_empty()).compare(operator, other),
            (Self::Bool(_), Self::Items(items)) => self.compare(operator, &Self::Bool(!items.is_empty())),
            (Self::Items(items), _) => items.iter().any(|i| Self::Text(i.text()).compare(operator, other)),
            (_, Self::Items(items)) => items.iter().any(|i| self.compare(operator, &Self::Text(i.text()))),
            _ => {
                let equality = matches!(operator, Operator::Equal | Operator::NotEqual);
                let order = match (self, other) {
                    (Self::Bool(_), _) | (_, Self::Bool(_)) if equality => Some(self.bool().cmp(&other.bool())),
                    (Self::Text(a), Self::Text(b)) if equality => Some(a.cmp(b)),
                    _ => self.number().partial_cmp(&other.number()),
                };
                match operator {
                    Operator::Equal => order == Some(Ordering::Equal),
                    Operator::NotEqual => order != Some(Ordering::Equal),
                    Operator::Less => order == Some(Ordering::Less),
                    Operator::LessOrEqual => matches!(order, Some(Ordering::Less | Ordering::Equal)),
                    Operator::Greater => order == Some(Ordering::Greater),
                    _ => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
                }
            }
        }
    }
}

/// What an expression is evaluated for: an item, its position from 1 and how many there are.
#[derive(Clone, Copy)]
struct Context<'a, 'i> {
    item: Item<'a, 'i>,
    position: usize,
    size: usize,
}

fn sorted<'a, 'i>(mut items: Vec<Item<'a, 'i>>) -> Vec<Item<'a, 'i>> {
    items.sort_by_key(Item::order);
    items.dedup();
    items
}

fn filter<'a, 'i>(items: Vec<Item<'a, 'i>>, predicates: &[Expr]) -> Result<Vec<Item<'a, 'i>>, String> {
    predicates.iter().try_fold(items, |items, predicate| {
        let size = items.len();
        let mut kept = Vec::new();
        for (at, item) in items.into_iter().enumerate() {
            let position = at + 1;
            let keep = match predicate.evaluate(Context { item, position, size })? {
                Value::Number(number) => number == position as f64,
                value => value.bool(),
            };
            if keep {
                kept.push(item);
            }
        }
        Ok(kept)
    })
}

impl Expr {
    fn evaluate<'a, 'i>(&self, context: Context<'a, 'i>) -> Result<Value<'a, 'i>, String> {
        Ok(match self {
            Self::Text(text) => Value::Text(text.clone()),
            Self::Number(number) => Value::Number(*number),
            Self::Negate(value) => Value::Number(-value.evaluate(context)?.number()),
            Self::Call(function, arguments) => call(*function, arguments, context)?,
            Self::Filter(value, predicates) => Value::Items(filter(value.evaluate(context)?.items()?, predicates)?),
            Self::Path(start, steps) => {
                let mut items = match start {
                    Start::Root => vec![Item::new(context.item.node.document().root())],
                    Start::Context => vec![context.item],
                    Start::Expr(value) => value.evaluate(context)?.items()?,
                };
                for step in steps {
                    let mut next = Vec::new();
                    for item in items {
                        let mut on_axis = item.axis(step.axis);
                        on_axis.retain(|i| i.matches(step.axis, &step.test));
                        next.append(&mut filter(on_axis, &step.predicates)?);
                    }
                    items = sorted(next);
                }
                Value::Items(items)
            }
            Self::Binary(operator, left, right) => {
                let left = left.evaluate(context)?;
                match operator {
                    Operator::Or if left.bool() => return Ok(Value::Bool(true)),
                    Operator::And if !left.bool() => return Ok(Value::Bool(false)),
                    _ => {}
                }
                let right = right.evaluate(context)?;
                match operator {
                    Operator::Or | Operator::And => Value::Bool(right.bool()),
                    Operator::Union => {
                        let mut items = left.items()?;
                        items.append(&mut right.items()?);
                        Value::Items(sorted(items))
                    }
                    Operator::Add => Value::Number(left.number() + right.number()),
                    Operator::Subtract => Value::Number(left.number() - right.number()),
                    Operator::Multiply => Value::Number(left.number() * right.number()),
                    Operator::Divide => Value::Number(left.number() / right.number()),
                    Operator::Modulo => Value::Number(left.number() % right.number()),
                    _ => Value::Bool(left.compare(*operator, &right)),
                }
            }
        })
    }
}

fn call<'a, 'i>(function: Function, arguments: &[Expr], context: Context<'a, 'i>) -> Result<Value<'a, 'i>, String> {
    let mut values = arguments.iter().map(|a| a.evaluate(context)).collect::<Result<Vec<_>, _>>()?;
    // The functions with an optional node or text are about the context's item without one.
    if values.is_empty() {
        values.push(Value::Items(vec![context.item]));
    }
    let text = |at: usize| values.get(at).map(Value::text).unwrap_or_default();
    let number = |at: usize| values.get(at).map_or(f64::NAN, Value::number);
    Ok(match function {
        Function::Last => Value::Number(context.size as f64),
        Function::Position => Value::Number(context.position as f64),
        Function::True => Value::Bool(true),
        Function::False => Value::Bool(false),
        Function::Count => Value::Number(values.remove(0).items()?.len() as f64),
        Function::Sum => Value::Number(values.remove(0).items()?.iter().map(|i| to_number(&i.text())).sum()),
        Function::LocalName | Function::NamespaceUri | Function::Name => {
            let item = values.remove(0).items()?.first().copied();
            let (name, namespace) = item.map_or(("", None), |i| i.name());
            let prefix = item.zip(namespace).and_then(|(i, namespace)| i.node.lookup_prefix(namespace)).filter(|p| !p.is_empty());
            Value::Text(match (function, prefix) {
                (Function::NamespaceUri, _) => namespace.unwrap_or_default().to_string(),
                (Function::Name, Some(prefix)) => format!("{prefix}:{name}"),
                _ => name.to_string(),
            })
        }
        Function::String => Value::Text(text(0)),
        Function::Concat => Value::Text(values.iter().map(Value::text).collect()),
        Function::StartsWith => Value::Bool(text(0).starts_with(&text(1))),
        Function::Contains => Value::Bool(text(0).contains(&text(1))),
        Function::SubstringBefore => Value::Text(text(0).split_once(&text(1)).map(|t| t.0.to_string()).unwrap_or_default()),
        Function::SubstringAfter => Value::Text(text(0).split_once(&text(1)).map(|t| t.1.to_string()).unwrap_or_default()),
        Function::Substring => {
            // Characters count from 1; the start and the length are rounded, and may lie outside the text.
            let start = round(number(1));
            let end = if values.len() > 2 { start + round(number(2)) } else { f64::INFINITY };
            let within = |at: usize| (at as f64 + 1.0) >= start && (at as f64 + 1.0) < end;
            Value::Text(text(0).chars().enumerate().filter(|(at, _)| within(*at)).map(|(_, c)| c).collect())
        }
        Function::StringLength => Value::Number(text(0).encode_utf16().count() as f64),
        Function::NormalizeSpace => Value::Text(text(0).split(is_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")),
        Function::Translate => {
            let (from, to) = (text(1), text(2).chars().collect::<Vec<_>>());
            Value::Text(text(0).chars().filter_map(|c| from.chars().position(|f| f == c).map_or(Some(c), |at| to.get(at).copied())).collect())
        }
        Function::Boolean => Value::Bool(values[0].bool()),
        Function::Not => Value::Bool(!values[0].bool()),
        Function::Number => Value::Number(number(0)),
        Function::Floor => Value::Number(number(0).floor()),
        Function::Ceiling => Value::Number(number(0).ceil()),
        Function::Round => Value::Number(round(number(0))),
    })
}

/// The string value of the first node the path selects.
pub fn select(xml: &str, path: &str) -> Result<Option<String>, String> {
    // A document may have a DTD; what it refers to outside the document is never read.
    let options = ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(xml, options).map_err(|e| format!("XML: {e}"))?;
    let expr = parse(path).ok_or_else(|| format!("XPath: {path}"))?;
    let context = Context { item: Item::new(doc.root()), position: 1, size: 1 };
    let items = expr.evaluate(context).and_then(Value::items).map_err(|e| format!("XPath: {path}: {e}"))?;
    Ok(items.first().map(Item::text))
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
        assert_eq!(get("/r/f[position()>1]/u"), Some("b".into()));
        assert_eq!(get("/r/f[contains(@id, '/')]/u"), Some("b".into()));
        assert_eq!(get("//f[not(@id)][2]"), Some("d".into()));
        assert_eq!(get("(//f)[3]"), Some("c".into()));
        // What is not valid, or not a node, is an error.
        for path in ["/r/f[", "/r/f/", "/r/f[u=]", "/r/x:f", "/r/f[nope()]", "count(//f)", "'a'", "//f[count(1)]"] {
            assert!(select(xml, path).is_err(), "{path}");
        }
    }

    #[test]
    fn expressions() {
        let xml = "<?xml version=\"1.0\"?><r><a n='5'>one</a><!--c--><a n='10'>two</a><b>x<i>y</i></b></r>";
        let get = |path: &str| select(xml, path).unwrap();
        assert_eq!(get("//b/preceding-sibling::a[1]"), Some("two".into()));
        assert_eq!(get("//i/../../a/@n"), Some("5".into()));
        assert_eq!(get("//i/ancestor::r/a[@n > 5]"), Some("two".into()));
        assert_eq!(get("//comment()"), Some("c".into()));
        assert_eq!(get("//b | //a"), Some("one".into()));
        assert_eq!(get("//*[starts-with(name(), 'b') and i]"), Some("xy".into()));
        assert_eq!(get("//a[@n * 2 = 20 or false()]"), Some("two".into()));
        assert_eq!(get("//a[substring(., 2, 1) = 'w']"), Some("two".into()));
        assert_eq!(get("//a[translate(., 'one', 'ONE') = 'ONE']"), Some("one".into()));
        assert_eq!(get("/r[sum(a/@n) = 15 and count(a) = 2]/b/text()"), Some("x".into()));
        assert_eq!(get("//a[string-length(normalize-space(' p  q ')) - 1]"), Some("two".into()));
        assert_eq!(get("//a[. = 'on' or -1 > 0]"), None);
        assert_eq!(get("/"), Some("onetwoxy".into()));
    }

    /// White space between elements is not in the document, as in the original.
    #[test]
    fn white_space() {
        let xml = "<r>\n  <a> s </a>\n  <b xml:space='preserve'> <c/></b>\n  <d><![CDATA[ ]]></d>\n</r>";
        assert_eq!(select(xml, "/r").unwrap(), Some(" s   ".into()));
        assert_eq!(select(xml, "/r/text()").unwrap(), None);
        assert_eq!(select(xml, "/r/node()[2]").unwrap(), Some(" ".into()));
        assert_eq!(select(xml, "//d").unwrap(), Some(" ".into()));
    }

    #[test]
    fn a_dtd_is_allowed() {
        assert_eq!(select("<!DOCTYPE r [<!ENTITY e 'v'>]><r>&e;</r>", "/r").unwrap(), Some("v".into()));
    }

    /// An expression that nests too deep is an error, not a stack overflow.
    #[test]
    fn long_expressions() {
        for (open, close) in [("(", ")"), ("-", ""), ("//r[", "]"), ("not(", ")"), ("1+", ""), ("r|", ""), ("r[1]/", "")] {
            for count in [20, 45, 49, 190, 100_000] {
                let path = format!("//r[{}1{}]", open.repeat(count), close.repeat(count));
                let _ = select("<r/>", &path);
            }
        }
        assert!(select("<r/>", &format!("/r[{}1{}]", "(".repeat(40), ")".repeat(40))).is_ok());
        assert!(select("<r/>", &format!("/r[{}1{}]", "(".repeat(100_000), ")".repeat(100_000))).is_err());
    }
}
