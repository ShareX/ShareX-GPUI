//! Every multi-line text box that doesn't wrap is clipped at its padding (#726): C#'s `TextBox` clips a line that
//! runs off at its `ScrollViewer`, inside the box's padding, and puts its bars there too. A GPUI Kit text area clips
//! at its own edge, outside its editor padding, so a text area made with `soft_wrap(false)` must be drawn through
//! `sharex_ui::text_area::clipped` (or `text_area_box`, which uses it), or be a centred box (`text_area::centred`,
//! which clips itself).

mod common;

/// No-wrap text areas left unclipped, each with why: the file (relative to `crates/`) and the state's name.
const ALLOWED: &[(&str, &str, &str)] = &[];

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

/// The no-wrap states a file makes, by name, and the line each is on; centred boxes clip themselves.
fn no_wrap_states(code: &str) -> Vec<(String, usize)> {
    let mut states = Vec::new();
    for (at, _) in code.match_indices("soft_wrap(false)") {
        let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = code[line_start..].lines().next().unwrap_or_default();
        if line.contains("text_area::centred(") {
            continue;
        }
        // The statement may start a few lines up (`let x = cx.new(|cx| {` then the state on its own lines).
        let name = code[..line_start].lines().rev().take(4).chain(std::iter::once(line)).find_map(state_name);
        let name = state_name(line).or(name);
        if let Some(name) = name {
            states.push((name.to_string(), code[..at].lines().count()));
        }
    }
    states
}

/// Whether the text at `at` is inside the argument list of a call to one of `calls`.
fn inside(source: &str, at: usize, calls: &[&str]) -> bool {
    let before = &source[..at];
    let Some(start) = calls.iter().filter_map(|w| before.rfind(w).map(|i| i + w.len())).max() else {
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
    true
}

/// The last name in a `Textarea::new(…)` argument: `&self.log` is `log`.
fn last_name(arg: &str) -> &str {
    arg.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).find(|s| !s.is_empty()).unwrap_or_default()
}

const CLIPS: &[&str] = &["text_area::clipped(", "text_area_box("];

#[test]
fn state_names_come_from_the_statement() {
    assert_eq!(state_name("        let log = cx.new(|cx| x);"), Some("log"));
    assert_eq!(state_name("text = Some(cx.new(|cx| x));"), Some("text"));
    assert_eq!(state_name("    output_view: cx.new(|cx| x),"), Some("output_view"));
    assert_eq!(state_name("    sharex_ui::scroll_bar::text_area("), None);
    assert_eq!(last_name("&self.log"), "log");
    assert_eq!(last_name("state"), "state");
}

#[test]
fn every_no_wrap_text_area_is_clipped_at_its_padding() {
    let crates = common::crates_dir();
    let files = common::all_crate_sources();
    let (mut checked, mut missing) = (0, Vec::new());
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        let code = &common::without_tests(&source);
        let states = no_wrap_states(code);
        if states.is_empty() {
            continue;
        }
        for (name, line) in &states {
            if ALLOWED.iter().any(|(f, n, _)| *f == rel && n == name) {
                continue;
            }
            checked += 1;
            // Each `Textarea::new` of this state, by name, inside a clip.
            let mut drawn = false;
            for (at, ctor) in code.match_indices("Textarea::new(") {
                let arg_start = at + ctor.len();
                let Some(len) = code[arg_start..].find(')') else { continue };
                if last_name(&code[arg_start..arg_start + len]) != name {
                    continue;
                }
                drawn = true;
                if !inside(code, at, CLIPS) {
                    missing.push(format!("{rel}:{}: Textarea::new({name}) is drawn without text_area::clipped", code[..at].lines().count()));
                }
            }
            // A state handed to a helper under another name (`editor_card(state, …)`): the file must still clip.
            if !drawn && !CLIPS.iter().any(|c| code.contains(c)) {
                missing.push(format!("{rel}:{line}: the no-wrap state `{name}` is drawn without text_area::clipped"));
            }
        }
    }
    assert!(checked >= 10, "found only {checked} no-wrap text areas; the search is broken");
    assert!(missing.is_empty(), "no-wrap text areas not clipped at their padding (#726; clip them, or add them to ALLOWED with why):\n{}", missing.join("\n"));
}
