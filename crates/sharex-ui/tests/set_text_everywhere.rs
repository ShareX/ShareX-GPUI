//! Text set from code in a text box or text area goes through `sharex_ui::text_undo::SetText::set_text` (#1303), which
//! clears the box's undo steps even when the text stays the same, as Avalonia's `TextBox.Text` setter does. GPUI Kit's
//! own `set_value` sends no event, so the same text set with it can't be seen and leaves the steps.

mod common;

/// A call of the kit's three-argument `set_value(value, window, cx)` on the line: `set_text`'s shape.
fn sets_a_box(line: &str) -> bool {
    let Some(at) = line.find(".set_value(") else { return false };
    let args = &line[at + ".set_value(".len()..];
    let Some(end) = args.rfind("cx)") else { return false };
    let args = &args[..end];
    let tail: Vec<&str> = args.rsplitn(2, ',').collect();
    tail.len() == 2 && tail[0].trim().is_empty() && tail[1].rsplit(',').next().is_some_and(|w| !w.trim().is_empty())
}

#[test]
fn text_set_from_code_goes_through_set_text() {
    let crates = common::crates_dir();
    let files = common::all_crate_sources();
    assert!(files.len() > 50, "found only {} source files under {}", files.len(), crates.display());
    let mut found = Vec::new();
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        if rel == "sharex-ui/src/text_undo/mod.rs" {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        let code = &common::without_tests(&source);
        for (number, line) in code.lines().enumerate() {
            if !line.trim_start().starts_with("//") && sets_a_box(line) {
                found.push(format!("{rel}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "text set with the kit's set_value (use sharex_ui::text_undo::SetText::set_text):\n{}", found.join("\n"));
}

#[test]
fn finds_the_kits_setter() {
    assert!(sets_a_box("state.update(cx, |s, cx| s.set_value(text, window, cx));"));
    assert!(sets_a_box("s.set_value(format!(\"{a}, {b}\"), w, cx);"));
    assert!(!sets_a_box("state.set_text(text, window, cx);"));
    assert!(!sets_a_box("self.layers.header.set_value(which, None);"));
}
