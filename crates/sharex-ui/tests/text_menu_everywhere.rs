//! Every text box in the app has ShareX's context flyout (`sharex_ui::text_menu`): a GPUI Kit `Input` or `Textarea`
//! built anywhere in the workspace must be wrapped in `text_menu::input` or `text_menu::textarea`, or it shows the
//! operating system's menu on a right-click (#568).

mod common;

/// Text boxes left without the flyout, each with why: the file (relative to `crates/`) and a piece of the line.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("sharex-ui/src/text_menu.rs", "", "the wrapper itself"),
    ("sharex-ui/src/fields.rs", "Input::new(state).appearance(false).px_0()", "a constructor; its callers wrap it"),
    ("sharex-ui/src/form.rs", "Input::new(state).appearance(false).px_0().py_0()", "a constructor; its callers wrap it"),
    ("sharex-app/src/app_settings/clipboard_formats.rs", "Textarea::new(&editor.format)", "opens its own variables menu"),
    ("sharex-editor/src/text_box.rs", "Textarea::new(&tb.state)", "the Image Editor's on-canvas text, not in a text box frame"),
];

const CONSTRUCTORS: &[&str] = &["Input::new(", "Textarea::new(", "fields::input(", "widgets::input(", "frame_input(", "text_input(input("];

/// Whether the text at `at` is inside the argument list of a `text_menu::input(` or `text_menu::textarea(` call.
fn wrapped(source: &str, at: usize) -> bool {
    let before = &source[..at];
    let Some(start) = ["text_menu::input(", "text_menu::textarea("].iter().filter_map(|w| before.rfind(w).map(|i| i + w.len())).max() else {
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

/// Whether the match is a real constructor call, not part of a longer name (`InputState::new(`, `NumberInput::new(`).
fn starts_a_name(source: &str, at: usize) -> bool {
    !source[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')
}

#[test]
fn every_text_box_has_the_text_box_flyout() {
    let crates = common::crates_dir();
    let files = common::all_crate_sources();
    assert!(files.len() > 50, "found only {} source files under {}", files.len(), crates.display());
    let mut missing = Vec::new();
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        // Unit tests build inputs without windows to draw a menu in.
        let code = &common::without_tests(&source);
        for ctor in CONSTRUCTORS {
            for (at, _) in code.match_indices(ctor) {
                if !starts_a_name(code, at) || wrapped(code, at) {
                    continue;
                }
                let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
                let line = code[line_start..].lines().next().unwrap_or_default();
                if line.trim_start().starts_with("//") || line.contains("fn ") {
                    continue;
                }
                if ALLOWED.iter().any(|(f, piece, _)| *f == rel && line.contains(piece)) {
                    continue;
                }
                missing.push(format!("{rel}:{}: {}", code[..at].lines().count(), line.trim()));
            }
        }
    }
    assert!(missing.is_empty(), "text boxes without sharex_ui::text_menu (wrap them, or add them to ALLOWED with why):\n{}", missing.join("\n"));
}
