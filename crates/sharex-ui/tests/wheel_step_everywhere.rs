//! Every scroll viewer moves 50px a wheel notch, as Avalonia's `ScrollContentPresenter` does, where GPUI moves three of
//! its lines (#917): it has the shared bar (`sharex_ui::scroll_bar::vertical`, `both`, `horizontal`,
//! `ScrollBarExt::vertical_scroll_bar`), or, where the C# `ScrollViewer` shows no bar, the step without one
//! (`ScrollBar::wheel_only`, `ScrollBarExt::wheel_step`). A viewer is an element with `overflow_y_scroll`, `overflow_x_scroll` or `overflow_scroll`, or a
//! `uniform_list`; its scroll handle is the one it tracks (`track_scroll`), and one of those calls must take the same
//! handle in the same file. The Image editor's canvas has its own bars and wheel (`scroll_bars.rs`, zoom on Ctrl).

mod common;

use common::rust_files;
use std::path::Path;

/// The crates scanned, under `crates/`.
const CRATES: &[&str] = &["sharex-ui", "sharex-app", "sharex-history-ui", "sharex-photo-editor-ui", "sharex-video-editor-ui", "sharex-editor"];

/// Viewers left without the step, each with why: the file (relative to `crates/`), the viewer's element id (or its
/// handle's name when it has no id), and the reason.
const ALLOWED: &[(&str, &str, &str)] = &[];

const VIEWERS: &[&str] = &[".overflow_y_scroll()", ".overflow_x_scroll()", ".overflow_scroll()", "uniform_list("];

/// Calls that give a handle the wheel step: the bar, the step alone, or a bar that leaves the wheel to the viewer.
const STEPS: &[&str] = &["scroll_bar::vertical(", "scroll_bar::both(", "scroll_bar::horizontal(", ".vertical_scroll_bar(", ".vertical_scroll_bar_inside_border(", ".wheel_step(", "ScrollBarExt::vertical_scroll_bar("];

/// The last name in an argument: `&self.list_scroll` is `list_scroll`, `&keys.scroll` is `scroll`, and
/// `self.rows.clone()` is `rows`.
fn last_name(mut arg: &str) -> &str {
    arg = arg.trim();
    while let Some(call) = arg.strip_suffix("()") {
        arg = &call[..call.rfind('.').unwrap_or(0)];
    }
    arg.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).find(|s| !s.is_empty()).unwrap_or_default()
}

/// Argument `n` (from 0) of the call whose `(` ends at `start`.
fn nth_arg(code: &str, start: usize, n: usize) -> &str {
    let (mut depth, mut from, mut index) = (0i32, start, 0);
    for (i, c) in code[start..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return if index == n { &code[from..start + i] } else { "" },
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                if index == n {
                    return &code[from..start + i];
                }
                index += 1;
                from = start + i + 1;
            }
            _ => {}
        }
    }
    ""
}

fn first_arg(code: &str, start: usize) -> &str {
    nth_arg(code, start, 0)
}

/// The handles' names the step calls in `code` take, with where each call is. The handle is the first argument, or the
/// second where the call is written as a function (`ScrollBarExt::vertical_scroll_bar(div, &handle, cx)`).
fn step_calls(code: &str) -> Vec<(usize, &str)> {
    let mut calls = Vec::new();
    for call in STEPS {
        for (at, _) in code.match_indices(call) {
            let n = usize::from(call.starts_with("ScrollBarExt::"));
            calls.push((at, last_name(nth_arg(code, at + call.len(), n))));
        }
    }
    calls.sort_unstable();
    calls
}

/// The names of the handles a file gives the wheel step.
fn stepped_handles(code: &str) -> Vec<&str> {
    step_calls(code).into_iter().map(|(_, name)| name).collect()
}

/// A viewer in a file: where it is, its element id (if one is near) and the handle it tracks (if it tracks one).
#[derive(Debug, PartialEq)]
struct Viewer {
    at: usize,
    line: usize,
    id: Option<String>,
    handle: Option<String>,
    /// The step call its handle was read from, when it tracks none of its own (a drop-down list).
    step: Option<usize>,
}

/// The viewers of a file. A viewer's handle is the first `track_scroll` after it and before the next viewer, or else
/// one just before it on the same element, or else the handle of a step call just before it on the same element (a
/// drop-down list made further up, whose bar is added before it scrolls); its id the nearest `.id("…")` before it,
/// within a few lines.
fn viewers(code: &str) -> Vec<Viewer> {
    let steps = step_calls(code);
    let mut at: Vec<usize> = VIEWERS.iter().flat_map(|v| code.match_indices(v).map(|(i, _)| i)).collect();
    at.sort_unstable();
    let (mut out, mut last_track) = (Vec::new(), 0);
    for (n, &start) in at.iter().enumerate() {
        let end = at.get(n + 1).copied().unwrap_or(code.len()).min(start + 6000);
        let after = code[start..end].find(".track_scroll(").map(|i| start + i);
        // Not one an earlier viewer took.
        let before_from = start.saturating_sub(800).max(last_track).min(start);
        let before = code[before_from..start].rfind(".track_scroll(").map(|i| before_from + i);
        if let Some(t) = after.or(before) {
            last_track = t + 1;
        }
        let tracked = after.or(before).map(|t| last_name(first_arg(code, t + ".track_scroll(".len())).to_string());
        let step = if tracked.is_some() { None } else { steps.iter().rev().find(|(at, _)| (before_from..start).contains(at)) };
        let handle = tracked.or_else(|| step.map(|(_, name)| name.to_string()));
        let id_from = start.saturating_sub(400);
        let id = code[id_from..start].rfind(".id(\"").map(|i| {
            let s = &code[id_from + i + 5..];
            s[..s.find('"').unwrap_or(0)].to_string()
        });
        out.push(Viewer { at: start, line: code[..start].lines().count(), id, handle, step: step.map(|(at, _)| *at) });
    }
    out
}

/// The code before a file's test module (`#[cfg(test)]` on a `mod`; one on a single item doesn't end the code).
fn without_tests(source: &str) -> &str {
    for (at, attr) in source.match_indices("#[cfg(test)]") {
        if source[at + attr.len()..].trim_start().starts_with("mod ") {
            return &source[..at];
        }
    }
    source
}

/// Which viewer each step call in `code` belongs to (an index into `viewers`): the one whose handle was read from it;
/// or else one of its name whose statement it is in, before the viewer's `overflow_*` call
/// (`.track_scroll(&h).wheel_step(&h).overflow_y_scroll()`); or else the nearest viewer before it that tracks a handle of
/// its name (a bar is its viewer's last child); or else the nearest one after it. So another viewer's bar on a handle of
/// the same name doesn't count for a viewer that has none.
fn owners(code: &str, viewers: &[Viewer]) -> Vec<Option<usize>> {
    step_calls(code)
        .into_iter()
        .map(|(at, name)| {
            if let Some(i) = viewers.iter().position(|v| v.step == Some(at)) {
                return Some(i);
            }
            let named = |v: &Viewer| v.handle.as_deref() == Some(name);
            // The statement a viewer is in starts after the last `;` before it.
            let same_statement = |v: &Viewer| v.at > at && !code[at..v.at].contains(';');
            if let Some(i) = viewers.iter().position(|v| named(v) && same_statement(v)) {
                return Some(i);
            }
            let before = viewers.iter().rposition(|v| v.at < at && named(v));
            before.or_else(|| viewers.iter().position(|v| v.at > at && named(v)))
        })
        .collect()
}

/// What is wrong in one file (`rel`, relative to `crates/`, its `code` without tests): viewers without a step call of
/// their own ([`owners`]), and entries of `allowed` that match no viewer, more than one, or one that has its step now.
/// Also returns how many viewers it checked.
fn problems(rel: &str, code: &str, allowed: &[(&str, &str, &str)]) -> (usize, Vec<String>) {
    let code = code.replace("\r\n", "\n");
    let viewers = viewers(&code);
    let mut stepped = vec![false; viewers.len()];
    for i in owners(&code, &viewers).into_iter().flatten() {
        stepped[i] = true;
    }
    let entries: Vec<_> = allowed.iter().filter(|(f, _, _)| *f == rel).collect();
    let (mut checked, mut out, mut used) = (0, Vec::new(), vec![0; entries.len()]);
    for (v, stepped) in viewers.iter().zip(stepped) {
        match entries.iter().position(|(_, k, _)| v.id.as_deref() == Some(*k) || v.handle.as_deref() == Some(*k)) {
            Some(i) => {
                used[i] += 1;
                if stepped {
                    out.push(format!("{rel}:{} {:?} is allowed but has the step now; take it off the list", v.line, entries[i].1));
                }
            }
            None => {
                checked += 1;
                if !stepped {
                    out.push(format!("{rel}:{} (id {:?}, handle {:?}) has no wheel step", v.line, v.id, v.handle));
                }
            }
        }
    }
    for (entry, n) in entries.iter().zip(used) {
        if n != 1 {
            out.push(format!("{rel}: allowed {:?} matches {n} viewers, not one", entry.1));
        }
    }
    (checked, out)
}

#[test]
fn finds_a_viewers_handle_and_id() {
    let code = r#"
        div().id("list").overflow_y_scroll().track_scroll(&self.list_scroll).child(x).vertical_scroll_bar(&self.list_scroll, cx)
        let a = div().id("menu").track_scroll(&self.scroll).overflow_y_scroll().child(y);
        uniform_list("rows", 3, f).track_scroll(self.rows.clone())
        div().overflow_y_scroll()
        rows.vertical_scroll_bar_inside_border(&keys.scroll, 1.0, cx).max_h(px(200.0)).overflow_y_scroll()
        ScrollBarExt::vertical_scroll_bar(div().child(list), &self.pages, cx)
    "#;
    let v = viewers(code);
    assert_eq!(v.iter().map(|v| v.handle.as_deref()).collect::<Vec<_>>(), [Some("list_scroll"), Some("scroll"), Some("rows"), None, Some("scroll")]);
    assert_eq!(v[0].id.as_deref(), Some("list"));
    assert_eq!(stepped_handles(code), ["list_scroll", "scroll", "pages"]);
    assert_eq!(last_name("&keys.scroll"), "scroll");
    assert_eq!(last_name("self.rows.clone()"), "rows");
    assert_eq!(without_tests("a\n#[cfg(test)]\nfn f() {}\nb\n#[cfg(test)]\nmod tests {}"), "a\n#[cfg(test)]\nfn f() {}\nb\n");
}

#[test]
fn a_bar_on_another_handle_of_the_same_name_doesnt_count() {
    let one = |id: &str, bar: bool| {
        let bar = if bar { ".vertical_scroll_bar(&scroll, cx)" } else { "" };
        format!("let scroll = keyed_scroll(\"{id}\", window, cx);\ndiv().id(\"{id}\").overflow_y_scroll().track_scroll(&scroll).child(x){bar};\n")
    };
    let both = one("a", true) + &one("b", true);
    assert_eq!(problems("f.rs", &both, &[]), (2, vec![]));
    // Viewer b lost its bar: a's bar on its own `scroll` doesn't cover it.
    let (_, p) = problems("f.rs", &(one("a", true) + &one("b", false)), &[]);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].starts_with("f.rs:4 "), "{p:?}");
    // The same in CRLF.
    let (_, p) = problems("f.rs", &(one("a", true) + &one("b", false)).replace('\n', "\r\n"), &[]);
    assert_eq!(p.len(), 1, "{p:?}");
    // b lost its bar while allowed c gained one, with all three on a `scroll`: both are reported.
    let swapped = one("a", true) + &one("b", false) + &one("c", true);
    let (_, p) = problems("f.rs", &swapped, &[("f.rs", "c", "why")]);
    assert_eq!(p.len(), 2, "{p:?}");
    // The same with c's step on its chain before it scrolls.
    let c_first = "div().id(\"c\").track_scroll(&scroll).wheel_step(&scroll).overflow_y_scroll().child(x);\n";
    let (_, p) = problems("f.rs", &(one("a", true) + &one("b", false) + c_first), &[("f.rs", "c", "why")]);
    assert_eq!(p.len(), 2, "{p:?}");
    let (_, p) = problems("f.rs", &(one("a", true) + &one("b", true) + c_first), &[]);
    assert!(p.is_empty(), "{p:?}");
}

#[test]
fn an_allowed_viewer_must_still_lack_the_step() {
    let code = "div().id(\"a\").overflow_y_scroll().track_scroll(&self.a).child(x);\n";
    assert_eq!(problems("f.rs", code, &[("f.rs", "a", "why")]), (0, vec![]));
    // It got its bar: the entry has to go.
    let fixed = "div().id(\"a\").overflow_y_scroll().track_scroll(&self.a).child(x).vertical_scroll_bar(&self.a, cx);\n";
    assert_eq!(problems("f.rs", fixed, &[("f.rs", "a", "why")]).1.len(), 1);
    // An entry that matches nothing.
    assert_eq!(problems("f.rs", code, &[("f.rs", "a", "why"), ("f.rs", "gone", "why")]).1.len(), 1);
}

#[test]
fn every_scroll_viewer_moves_50px_a_notch() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (mut checked, mut found, mut seen) = (0, Vec::new(), Vec::new());
    for name in CRATES {
        let mut files = Vec::new();
        rust_files(&crates.join(name).join("src"), &mut files);
        for file in files {
            let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
            let source = std::fs::read_to_string(&file).unwrap();
            let (n, p) = problems(&rel, without_tests(&source), ALLOWED);
            checked += n;
            found.extend(p);
            seen.push(rel);
        }
    }
    found.extend(ALLOWED.iter().filter(|(f, _, _)| !seen.iter().any(|s| s == f)).map(|(f, k, _)| format!("{f}: allowed {k:?}, but the file is gone")));
    assert!(checked > 50, "found only {checked} viewers; the scan is broken");
    assert!(found.is_empty(), "scroll viewers without the wheel step (give them the shared bar or `wheel_step`, or allow them with a reason):\n{}", found.join("\n"));
}
