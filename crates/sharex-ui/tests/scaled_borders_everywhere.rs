//! Every border is drawn at the width Avalonia gives a `BorderThickness` at the window's scale (#1080): through
//! `sharex_ui::border::ScaledBorder` (`scaled_border(1.0)` and the like), not GPUI's fixed `border_1()`, `border_t_1()`
//! or a literal `border(px(1.0))`, which stay 1 device pixel at 150% where the reference draws 2. And every view's
//! `render` records its window's scale first (`border::set_scale(window)`), so the borders it and the views inside it
//! build that frame are at that window's scale.
//!
//! Jaex's crates (`sharex-editor`, `sharex-annotate`, `sharex-region`, `sharex-capture`, `sharex-render`) are their own
//! area: their border widths aren't scanned (#1080), but the views in `sharex-editor` and `sharex-region` build
//! `sharex_ui` controls, so they record their window's scale too.

mod common;

use common::rust_files;
use std::path::{Path, PathBuf};

/// The crates scanned, under `crates/`.
const CRATES: &[&str] = &["sharex-ui", "sharex-app", "sharex-history-ui", "sharex-photo-editor-ui", "sharex-media-ui", "sharex-video-editor-ui", "sharex-audio-editor-ui"];

/// The crates whose views must record their window's scale: [`CRATES`] and the ones that only use `sharex_ui`'s
/// bordered controls.
const VIEW_CRATES: &[&str] = &["sharex-ui", "sharex-app", "sharex-history-ui", "sharex-photo-editor-ui", "sharex-media-ui", "sharex-video-editor-ui", "sharex-audio-editor-ui", "sharex-editor", "sharex-region"];

/// Fixed border widths left as they are, each with why: the file (relative to `crates/`), the call as written, and the
/// reason.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("sharex-photo-editor-ui/src/color_picker.rs", ".border(px(1.5))", "the field marker is an `Ellipse` stroke, which layout rounding doesn't touch"),
];

const SIDES: &[&str] = &["", "_t", "_b", "_l", "_r", "_x", "_y"];

/// The code of a file without its `//` comments, line by line.
fn code_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(|l| match l.find("//") {
            Some(at) if !l[..at].contains('"') => &l[..at],
            _ => l,
        })
        .collect()
}

/// The fixed border calls in a line of code: `.border_1()`, `.border_t_2()` and the like, and `.border(px(1.0))` or
/// `.border_b(px(2.))` with a number literal.
fn fixed_borders(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    for side in SIDES {
        let call = format!(".border{side}_");
        for (at, _) in line.match_indices(&call) {
            let rest = &line[at + call.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() && digits != "0" && rest[digits.len()..].starts_with("()") {
                found.push(format!("{call}{digits}()"));
            }
        }
        let call = format!(".border{side}(");
        for (at, _) in line.match_indices(&call) {
            let rest = &line[at + call.len()..];
            let Some(rest) = rest.strip_prefix("px(").or_else(|| rest.strip_prefix("gpui::px(")) else { continue };
            let literal: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            if !literal.is_empty() && rest[literal.len()..].starts_with("))") && !literal.trim_matches(['0', '.']).is_empty() {
                found.push(format!(".border{side}(px({literal}))"));
            }
        }
    }
    found
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn files(crates: &[&str]) -> Vec<(String, String)> {
    let root = crates_dir();
    let mut out = Vec::new();
    for krate in crates {
        let mut files = Vec::new();
        rust_files(&root.join(krate).join("src"), &mut files);
        for f in files {
            let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, std::fs::read_to_string(&f).unwrap()));
        }
    }
    out
}

#[test]
fn no_fixed_border_widths() {
    let mut bad = Vec::new();
    for (rel, text) in files(CRATES) {
        for (n, line) in code_lines(&text).into_iter().enumerate() {
            for call in fixed_borders(line) {
                if !ALLOWED.iter().any(|(f, c, _)| *f == rel && *c == call) {
                    bad.push(format!("{rel}:{}: {call}", n + 1));
                }
            }
        }
    }
    assert!(bad.is_empty(), "use sharex_ui::border::ScaledBorder (scaled_border(1.0) and the like) for:\n{}", bad.join("\n"));
}

#[test]
fn every_view_records_its_windows_scale() {
    let (mut bad, mut views) = (Vec::new(), 0);
    for (rel, text) in files(VIEW_CRATES) {
        let code = code_lines(&text).join("\n");
        let mut from = 0;
        while let Some(at) = code[from..].find("impl").map(|i| from + i) {
            from = at + 4;
            let head = &code[at..code[at..].find('{').map_or(code.len(), |i| at + i)];
            let is_render = head.split_whitespace().any(|w| w == "Render" || w == "gpui::Render") && head.contains(" for ");
            if !is_render {
                continue;
            }
            let Some(render) = code[at..].find("fn render").map(|i| at + i) else { continue };
            views += 1;
            let body = code[render..].find('{').map_or(code.len(), |i| render + i + 1);
            let first = code[body..].trim_start();
            if !(first.starts_with("crate::border::set_scale(") || first.starts_with("sharex_ui::border::set_scale(")) {
                let line = code[..render].bytes().filter(|&b| b == b'\n').count() + 1;
                bad.push(format!("{rel}:{line}"));
            }
        }
    }
    // The scan sees the views (about a hundred when this was written).
    assert!(views > 50, "{views} views found");
    assert!(bad.is_empty(), "start these views' render with `sharex_ui::border::set_scale(window);`:\n{}", bad.join("\n"));
}

#[test]
fn the_scan_finds_fixed_widths() {
    assert_eq!(fixed_borders("div().border_1().border_t_2()"), [".border_1()", ".border_t_2()"]);
    assert_eq!(fixed_borders("d.border(px(2.0)).border_b(gpui::px(1.))"), [".border(px(2.0))", ".border_b(px(1.))"]);
    assert!(fixed_borders("d.border_0().border(px(0.0)).border(px(width)).scaled_border(1.0).border_color(c)").is_empty());
}
