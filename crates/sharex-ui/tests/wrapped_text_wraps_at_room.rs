//! Every multi-line text box that wraps its lines wraps them at the edge of its room (#1636): C#'s `TextBox` wraps at
//! its `ScrollViewer`, inside the box's padding. A GPUI Kit text area wraps its lines 10px short of its text's edge
//! (its `RIGHT_MARGIN`), so a text area that wraps (GPUI Kit's default, or `soft_wrap(true)`) must be drawn through
//! `sharex_ui::text_area::wrap_room`, `clipped_wrapping` or `text_area_box` (told that it wraps), which give it that
//! margin back.

mod common;

/// Wrapping text areas drawn without the margin given back, each with why: the file (relative to `crates/`) and the
/// state's name.
const ALLOWED: &[(&str, &str, &str)] = &[
    // The Image editor's text on the canvas: a text area as wide as its text (or its balloon), measured by hand, not a
    // `TextBox` in a window.
    ("sharex-editor/src/text_box.rs", "state", "canvas text sized to its text"),
    // The Photo editor's text on the canvas, laid out by its own text layout and sized to it.
    ("sharex-photo-editor-ui/src/text_editing.rs", "input", "canvas text sized to its text"),
];

const WRAPS: &[&str] = &["text_area::wrap_room(", "text_area::clipped_wrapping(", "text_area_box("];

/// The name a statement's line gives the state it makes: `let log = …`, `text = Some(…)`, `field: …`.
fn state_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line.strip_prefix("let ").map(|r| r.strip_prefix("mut ").unwrap_or(r)).unwrap_or(line);
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let (name, after) = rest.split_at(end);
    let after = after.trim_start();
    let assigns = (after.starts_with('=') && !after.starts_with("==")) || (after.starts_with(':') && !after.starts_with("::"));
    (!name.is_empty() && assigns).then_some(name)
}

/// The wrapping states a file makes, by name, and the line each is on: every `TextareaState::new` whose statement
/// doesn't turn wrapping off.
fn wrapping_states(code: &str) -> Vec<(String, usize)> {
    let mut states = Vec::new();
    for (at, _) in code.match_indices("TextareaState::new(") {
        let statement = &code[at..at + code[at..].find(';').unwrap_or(code.len() - at)];
        if statement.contains("soft_wrap(false)") {
            continue;
        }
        let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = code[line_start..].lines().next().unwrap_or_default();
        // The statement may start a few lines up (`let x = cx.new(|cx| {` then the state on its own lines).
        let name = state_name(line).or_else(|| code[..line_start].lines().rev().take(4).find_map(state_name));
        // A state made where it is stored (`RowControl::Lines(cx.new(…))`) has no name: its file must use a wrapper.
        states.push((name.unwrap_or(UNNAMED).to_string(), code[..at].lines().count()));
    }
    states
}

/// The name given to a state made without one.
const UNNAMED: &str = "?";

/// Whether the text at `at` is inside the argument list of a call to one of the wrappers, and a `text_area_box` is
/// told that its text area wraps (its fourth argument, `wraps`, is `true`).
fn inside(source: &str, at: usize, calls: &[&str]) -> bool {
    let before = &source[..at];
    let Some((start, call)) = calls.iter().filter_map(|w| before.rfind(w).map(|i| (i + w.len(), *w))).max() else {
        return false;
    };
    let mut depth = 1i32;
    for c in source[start..at].chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return false;
        }
    }
    call != "text_area_box(" || argument(source, start, 3).is_some_and(|a| a == "true")
}

/// The `n`th argument (from 0) of the call whose argument list starts at `start`, trimmed.
fn argument(source: &str, start: usize, n: usize) -> Option<&str> {
    let (mut depth, mut index, mut from) = (0i32, 0, start);
    for (i, c) in source[start..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return (index == n).then(|| source[from..start + i].trim()),
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                if index == n {
                    return Some(source[from..start + i].trim());
                }
                index += 1;
                from = start + i + 1;
            }
            _ => {}
        }
    }
    None
}

/// Whether the text area made at `at` is drawn through a wrapper: inside one there, or bound to a name
/// (`let text_area = …Textarea::new(…)…;`) that a wrapper takes later.
fn wrapped(code: &str, at: usize) -> bool {
    if inside(code, at, WRAPS) {
        return true;
    }
    let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
    // The nearest `let` above whose statement is still open there (a `let` line ending in `;` is a statement of its own).
    let lines = std::iter::once(&code[line_start..at]).chain(code[..line_start].lines().rev().take(3));
    let open = |l: &&str| l.trim_start().starts_with("let ") && !l.trim_end().ends_with(';');
    let Some(var) = lines.filter(open).find_map(state_name) else {
        return false;
    };
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    code[at..].match_indices(var).any(|(i, _)| {
        let pos = at + i;
        !word(code[..pos].chars().next_back()) && !word(code[pos + var.len()..].chars().next()) && inside(code, pos, WRAPS)
    })
}

/// The last name in a `Textarea::new(…)` argument: `&self.text` is `text`.
fn last_name(arg: &str) -> &str {
    arg.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).find(|s| !s.is_empty()).unwrap_or_default()
}

#[test]
fn wrapping_states_are_found_by_their_statement() {
    let code = "let a = cx.new(|cx| x(TextareaState::new(window, cx)));\nlet b = cx.new(|cx| x(TextareaState::new(window, cx).soft_wrap(false)));\nlet c = cx.new(|cx| {\n    x(\n        TextareaState::new(window, cx)\n            .soft_wrap(true),\n    )\n});";
    let names: Vec<String> = wrapping_states(code).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["a", "c"]);
    assert_eq!(wrapping_states("Row::Lines(cx.new(|cx| x(TextareaState::new(window, cx))))").len(), 1);
}

#[test]
fn a_text_area_box_counts_only_when_told_it_wraps() {
    let code = "text_area_box(&s, Top, size, true, enabled, &p, Textarea::new(&s), cx)";
    assert!(inside(code, code.find("Textarea::new").unwrap(), WRAPS));
    let code = "text_area_box(&s, Top, size, false, enabled, &p, Textarea::new(&s), cx)";
    assert!(!inside(code, code.find("Textarea::new").unwrap(), WRAPS));
    let code = "text_area::wrap_room(&s, f(Textarea::new(&s)), cx)";
    assert!(inside(code, code.find("Textarea::new").unwrap(), WRAPS));
}

#[test]
fn every_wrapping_text_area_wraps_at_its_room() {
    let crates = common::crates_dir();
    let files = common::all_crate_sources();
    let (mut checked, mut missing) = (0, Vec::new());
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        let code = &common::without_tests(&source);
        for (name, line) in wrapping_states(code) {
            if ALLOWED.iter().any(|(f, n, _)| *f == rel && *n == name) {
                continue;
            }
            checked += 1;
            // Each `Textarea::new` of this state, by name, inside one of the wrappers.
            let mut drawn = false;
            if name == UNNAMED {
                if !WRAPS.iter().any(|w| code.contains(w)) {
                    missing.push(format!("{rel}:{line}: a wrapping state is drawn without text_area::wrap_room"));
                }
                continue;
            }
            for (at, ctor) in code.match_indices("Textarea::new(") {
                let arg_start = at + ctor.len();
                let Some(len) = code[arg_start..].find(')') else { continue };
                if last_name(&code[arg_start..arg_start + len]) != name {
                    continue;
                }
                drawn = true;
                if !wrapped(code, at) {
                    missing.push(format!("{rel}:{}: Textarea::new({name}) wraps 10px short of its room", code[..at].lines().count()));
                }
            }
            // A state handed to a helper under another name: the file must still use a wrapper.
            if !drawn && !WRAPS.iter().any(|w| code.contains(w)) {
                missing.push(format!("{rel}:{line}: the wrapping state `{name}` is drawn without text_area::wrap_room"));
            }
        }
    }
    assert!(checked >= 10, "found only {checked} wrapping text areas; the search is broken");
    assert!(missing.is_empty(), "wrapping text areas that wrap short of their room (#1636; use text_area::wrap_room, or add them to ALLOWED with why):\n{}", missing.join("\n"));
}
