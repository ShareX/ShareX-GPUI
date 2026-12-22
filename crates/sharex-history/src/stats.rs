//! `HistoryHelpers.OutputStats`: the text report of the History window's Stats dialog.

use crate::HistoryItem;
use chrono::Datelike;
use sharex_l10n::{history as s, tr};

/// Counts values in first-seen order, then sorts by count, most first (a stable sort like `OrderByDescending`).
/// An index by value keeps this linear in a large history with many distinct extensions or hosts.
fn count<K: Eq + std::hash::Hash + Clone>(values: impl Iterator<Item = K>) -> Vec<(K, usize)> {
    let mut groups: Vec<(K, usize)> = Vec::new();
    let mut index: std::collections::HashMap<K, usize> = std::collections::HashMap::new();
    for v in values {
        match index.get(&v) {
            Some(&i) => groups[i].1 += 1,
            None => {
                index.insert(v.clone(), groups.len());
                groups.push((v, 1));
            }
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.1));
    groups
}

/// `FileHelpers.GetFileNameExtension`: the text after the last dot, with `tar.` kept for `.tar.*` files.
pub fn file_name_extension(name: &str) -> String {
    let Some(pos) = name.rfind('.') else { return String::new() };
    let ext = &name[pos + 1..];
    let rest = &name[..pos];
    match rest.rfind('.') {
        Some(p2) if rest[p2 + 1..].eq_ignore_ascii_case("tar") => format!("{}.{ext}", &rest[p2 + 1..]),
        _ => ext.to_string(),
    }
}

pub fn output_stats(items: &[HistoryItem]) -> String {
    let empty = tr(s::HistoryHelpers_Empty);
    let total = items.len().max(1) as f32;
    let percent = |n: usize| (n as f32 / total * 100.0).round();
    let mut out = String::new();
    out.push_str(tr(s::HistoryHelpers_HistoryItemCounts));
    out.push('\n');
    out.push_str(&format!("{} {}\n", tr(s::HistoryHelpers_Total), items.len()));
    let types: Vec<String> = count(items.iter().map(|i| i.kind.clone())).into_iter().map(|(k, n)| format!("{k}: {n} ({}%)", percent(n))).collect();
    out.push_str(&types.join("\n"));
    out.push_str("\n\n");

    out.push_str(tr(s::HistoryHelpers_YearlyUsages));
    out.push('\n');
    let mut years: Vec<(i32, usize)> = count(items.iter().map(|i| i.date_time.map(|d| d.with_timezone(&chrono::Local).year()).unwrap_or(1)));
    years.sort_by_key(|y| std::cmp::Reverse(y.0));
    let years: Vec<String> = years.into_iter().map(|(y, n)| format!("{y}: {n} ({}%)", percent(n))).collect();
    out.push_str(&years.join("\n"));
    out.push_str("\n\n");

    out.push_str(tr(s::HistoryHelpers_FileExtensions));
    out.push('\n');
    let extensions = count(
        items
            .iter()
            .filter(|i| !i.file_name.is_empty() && !i.file_name.ends_with(')'))
            .map(|i| file_name_extension(&i.file_name))
            .map(|e| if e.trim().is_empty() { empty.to_string() } else { e }),
    );
    let lines: Vec<String> = extensions.into_iter().map(|(k, n)| format!("[{n}] {k}")).collect();
    out.push_str(&lines.join("\n"));
    out.push_str("\n\n");

    out.push_str(tr(s::HistoryHelpers_Hosts));
    out.push('\n');
    let hosts = count(items.iter().map(|i| if i.host.trim().is_empty() { empty.to_string() } else { i.host.clone() }));
    let lines: Vec<String> = hosts.into_iter().map(|(k, n)| format!("[{n}] {k}")).collect();
    out.push_str(&lines.join("\n"));
    out.push_str("\n\n");

    out.push_str(tr(s::HistoryHelpers_ProcessNames));
    out.push('\n');
    let names = count(items.iter().map(|i| match i.process_name() {
        Some(n) if !n.trim().is_empty() => n.to_string(),
        _ => empty.to_string(),
    }));
    let lines: Vec<String> = names.into_iter().map(|(k, n)| format!("[{n}] {k}")).collect();
    out.push_str(&lines.join("\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(file_name_extension("a.png"), "png");
        assert_eq!(file_name_extension("a.tar.gz"), "tar.gz");
        assert_eq!(file_name_extension("noext"), "");
    }
}
