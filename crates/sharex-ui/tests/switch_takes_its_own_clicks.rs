//! A `ToggleSwitch` takes clicks only on itself (#643): a switch built anywhere in the workspace goes through
//! `sharex_ui::form` (`switch`, `switch_row`, `switch_with_content`, `toggle_switch`), which give it Fluent's size
//! and hit target, so a row's text beside it doesn't toggle it. A bare `switch_pill` is only for rows that C# makes
//! one button, with the switch drawn inside (`LabeledToggleSwitch`, the tool grid's visibility rows).

mod common;

/// Pills drawn outside `sharex_ui::form`, each with why: the file (relative to `crates/`) and a piece of the line.
const ALLOWED_PILLS: &[(&str, &str, &str)] = &[
    ("sharex-ui/src/tool_grid.rs", "switch_pill(entry.visible", "the row is a `ToggleButton` with the switch inside"),
    ("sharex-editor/src/background_panel.rs", "switch_pill(smart_on", "`LabeledToggleSwitch`: the row is a `ToggleButton`"),
    ("sharex-editor/src/effects_panel.rs", "switch_pill(on", "`LabeledToggleSwitch`: the row is a `ToggleButton`"),
];

#[test]
fn every_switch_comes_from_the_form_builders() {
    let crates = common::crates_dir();
    let files = common::all_crate_sources();
    assert!(files.len() > 50, "found only {} source files under {}", files.len(), crates.display());
    let mut found = Vec::new();
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        if rel == "sharex-ui/src/form.rs" || rel == "sharex-ui/src/a11y.rs" {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        let code = &common::without_tests(&source);
        for (number, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let pill = line.contains("switch_pill(") && !ALLOWED_PILLS.iter().any(|(f, piece, _)| *f == rel && line.contains(piece));
            if pill || line.contains("a11y::switch(") || line.contains("ControlA11y::switch(") {
                found.push(format!("{rel}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "switches built by hand (use sharex_ui::form::switch_row, switch or switch_with_content):\n{}", found.join("\n"));
}
