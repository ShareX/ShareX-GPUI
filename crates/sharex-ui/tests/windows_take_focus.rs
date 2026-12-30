//! GPUI sends keys to no element of a window where nothing has the focus, so a window that takes part in Tab
//! (`focus::tab_navigation`) but never focuses anything can't be used with the keyboard until it is clicked. Image
//! comparer, Borderless window, Analyze image and the Mouse highlighter settings opened that way.

mod common;

#[test]
fn every_window_with_tab_navigation_focuses_something() {
    let mut missing = Vec::new();
    let mut windows = 0;
    for path in common::all_crate_sources() {
        let source = common::without_tests(&std::fs::read_to_string(&path).unwrap());
        let code: String = source.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        if !code.contains("focus::tab_navigation") {
            continue;
        }
        windows += 1;
        if !["focus::initial_focus(", "window.focus("].iter().any(|call| code.contains(call)) {
            missing.push(path.strip_prefix(common::crates_dir()).unwrap().display().to_string());
        }
    }
    assert!(windows > 30, "only {windows} windows found: has `tab_navigation` been renamed?");
    assert!(missing.is_empty(), "make the root's focus handle with `sharex_ui::focus::initial_focus`: {missing:#?}");
}
