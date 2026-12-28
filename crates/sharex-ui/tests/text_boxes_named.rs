//! Every text box in the app has a name for screen readers, which otherwise read "edit" and its text: a GPUI Kit `Input`
//! goes through `sharex_ui::a11y::text_input`, and a `Textarea` has an `aria_label`.

mod common;

/// The files that make text boxes for others to name.
const CONSTRUCTORS_IN: &[&str] = &["sharex-ui/src/fields.rs", "sharex-ui/src/form.rs", "sharex-history-ui/src/widgets.rs"];

const INPUTS: &[&str] = &["Input::new(", "fields::input(", "widgets::input(", "frame_input("];

/// The calls chained on what starts at `at`, up to the end of the argument or statement it is in.
fn chained(code: &str, at: usize) -> &str {
    let mut depth = 0i32;
    for (i, c) in code[at..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if depth < 0 || depth == 0 && matches!(c, ',' | ';') {
            return &code[at..at + i];
        }
    }
    &code[at..]
}

/// Whether the text at `at` is inside the arguments of an `a11y::text_input(` call.
fn in_text_input(code: &str, at: usize) -> bool {
    const CALL: &str = "a11y::text_input(";
    let Some(start) = code[..at].rfind(CALL).map(|i| i + CALL.len()) else { return false };
    let mut depth = 1i32;
    code[start..at].chars().all(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth > 0
    })
}

#[test]
fn every_text_box_has_a_name() {
    let crates = common::crates_dir();
    let mut unnamed = Vec::new();
    let mut found = 0;
    for file in common::all_crate_sources() {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        if CONSTRUCTORS_IN.contains(&rel.as_str()) {
            continue;
        }
        let code = common::without_tests(&std::fs::read_to_string(&file).unwrap());
        let inputs = INPUTS.iter().flat_map(|c| code.match_indices(c).map(|(at, _)| (at, false)));
        let areas = code.match_indices("Textarea::new(").map(|(at, _)| (at, true));
        for (at, area) in inputs.chain(areas) {
            let line = &code[code[..at].rfind('\n').map_or(0, |i| i + 1)..at];
            // Part of a longer name (`NumberInput::new(`), a comment, or the function itself.
            if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') || line.trim_start().starts_with("//") || line.ends_with("fn ") {
                continue;
            }
            found += 1;
            let named = chained(&code, at).contains(".aria_label(") || !area && in_text_input(&code, at);
            if !named {
                unnamed.push(format!("{rel}:{}", code[..at].lines().count()));
            }
        }
    }
    assert!(found > 50, "found only {found} text boxes");
    assert!(unnamed.is_empty(), "text boxes without a name for screen readers (sharex_ui::a11y::text_input, or .aria_label):\n{}", unnamed.join("\n"));
}
