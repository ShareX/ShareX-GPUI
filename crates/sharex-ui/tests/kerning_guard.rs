//! Every text GPUI shapes is kerned, as the reference's HarfBuzz shapes it (#1089): GPUI's DirectWrite backend applies
//! `kern` only when the font's features ask for it. So in a crate that draws with GPUI, a font family is set only
//! through `sharex_ui::fonts::TextFont::text_font` (which sets the features with it), a `gpui::Font` is built only from
//! `sharex_ui::fonts::font` (a view's render runs before its root's text style applies), and a width is never added up
//! from glyph advances, which can't kern (`sharex_ui::fonts::Shaper` shapes before a window exists).

mod common;

use common::{rust_files, without_tests};
use std::path::Path;

/// Crates left as they are, each with why.
const SKIPPED_CRATES: &[(&str, &str)] = &[
    ("sharex-editor", "the Image Editor is Jaex's; its two hand-built fonts are listed on #1089 for him"),
    ("sharex-region", "Region Capture is Jaex's; listed on #1089 for him"),
];

/// Lines allowed a pattern: the file (relative to `crates/`), the pattern and a piece of the line, which are the helpers
/// themselves.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("sharex-ui/src/lib.rs", ".font_family(", "self.font_family(family).font_features(features())"),
    ("sharex-ui/src/lib.rs", "gpui::font(", "Font { features: features(), ..gpui::font(family) }"),
    // GPUI's text system wrapped on Windows: the pass-through, and one glyph's advance inside a cluster it mirrors (#1284).
    ("sharex-ui/src/sys/windows.rs", ".advance(", "self.inner.advance(font_id, glyph_id)"),
    // GPUI's text system wrapped on Linux: the pass-through (#1294).
    ("sharex-ui/src/sys/linux_platform.rs", ".advance(", "self.inner.advance(font_id, glyph_id)"),
];

const PATTERNS: &[(&str, &str)] = &[
    (".font_family(", "use `.text_font(` (sharex_ui::fonts::TextFont), which sets the kerned features with the family"),
    ("gpui::font(", "use `sharex_ui::fonts::font(`, which carries the kerned features"),
    (".advance(", "an advance sum isn't kerned: shape the line (`sharex_ui::fonts::Shaper`, or the window's text system)"),
    (".layout_width(", "a character's width isn't kerned: shape the line (`sharex_ui::fonts::Shaper`)"),
    ("FontFeatures::default()", "text is shaped with `sharex_ui::fonts::features()`"),
];

/// Whether a crate draws with GPUI: its manifest depends on the `gpui` workspace dependency.
fn uses_gpui(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|m| m.lines().any(|l| ["gpui ", "gpui=", "gpui."].iter().any(|p| l.trim_start().starts_with(p))))
}

#[test]
fn text_is_shaped_with_the_kerned_features_everywhere() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap().flatten() {
        let dir = entry.path();
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        if !uses_gpui(&dir) || SKIPPED_CRATES.iter().any(|(c, _)| *c == name) {
            continue;
        }
        let src = dir.join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    assert!(files.len() > 50, "found only {} source files under {}", files.len(), crates.display());
    let mut found = Vec::new();
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        // Unit tests measure with made-up advances and need no window.
        let code = &without_tests(&source);
        for (number, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for (pattern, fix) in PATTERNS {
                if line.contains(pattern) && !ALLOWED.iter().any(|(f, p, l)| *f == rel && p == pattern && line.contains(l)) {
                    found.push(format!("{rel}:{}: `{pattern}`: {fix}", number + 1));
                }
            }
            // A hand-built font takes the rest of its fields, the features among them, from a kerned font.
            if (line.contains("gpui::Font {") || line.contains(" Font {")) && !line.contains("fn ") && !line.contains("struct ") {
                let kerned = ["fonts::font(", "features: features()"].iter().any(|k| line.contains(k));
                if !kerned {
                    found.push(format!("{rel}:{}: a `Font` not built from `sharex_ui::fonts::font`", number + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "text shaped without kerning (#1089):\n{}", found.join("\n"));
}
