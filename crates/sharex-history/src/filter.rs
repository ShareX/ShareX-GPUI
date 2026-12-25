//! `HistoryFilter`: the search box and the advanced filters of the history windows.

use crate::HistoryItem;
use chrono::NaiveDate;

/// `text` in lower case a character at a time, with one form of the Greek sigma: `str::to_lowercase` writes the last
/// one of a word another way, so a word in capitals would not be found in itself.
fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase).map(|c| if c == 'ς' { 'σ' } else { c })
}

/// Puts [`folded`] `text` into `buffer`, most of which is ASCII and needs no look at each character.
fn fold_into(text: &str, buffer: &mut String) {
    buffer.clear();
    if text.is_ascii() {
        buffer.push_str(text);
        buffer.make_ascii_lowercase();
    } else {
        buffer.extend(folded(text));
    }
}

/// A case-insensitive wildcard pattern (`?` is any character, `*` any run of characters) that matches anywhere
/// in a text, like ShareX's escaped `Regex` built from the search text.
#[derive(Clone, Debug)]
pub struct Wildcard {
    pattern: Vec<char>,
    /// The pattern when it has no wildcard: looking for it is several times as quick.
    plain: Option<String>,
}

impl Wildcard {
    pub fn new(pattern: &str) -> Self {
        let plain = (!pattern.contains(['*', '?'])).then(|| folded(pattern).collect());
        Self { pattern: folded(pattern).collect(), plain }
    }

    /// Runs for every item on each search keystroke, so it lowercases the text a character at a time and reuses two
    /// rows instead of allocating per character.
    pub fn is_match(&self, text: &str) -> bool {
        if let Some(plain) = &self.plain {
            let mut lowered = String::with_capacity(text.len());
            fold_into(text, &mut lowered);
            return lowered.contains(plain.as_str());
        }
        // The pattern may start at any position: match `*pattern` against every suffix's prefix, which is
        // `*pattern*` against the whole text.
        let p = &self.pattern;
        // dp[j]: the pattern's first j characters match a substring ending at the current text position.
        let mut dp = vec![false; p.len() + 1];
        let mut next = vec![false; p.len() + 1];
        dp[0] = true;
        for j in 1..=p.len() {
            dp[j] = dp[j - 1] && p[j - 1] == '*';
        }
        if dp[p.len()] {
            return true;
        }
        for c in folded(text) {
            next[0] = true;
            for j in 1..=p.len() {
                next[j] = match p[j - 1] {
                    '*' => next[j - 1] || dp[j],
                    '?' => dp[j - 1],
                    pc => dp[j - 1] && pc == c,
                };
            }
            if next[p.len()] {
                return true;
            }
            std::mem::swap(&mut dp, &mut next);
        }
        false
    }
}

#[derive(Clone, Debug, Default)]
pub struct HistoryFilter {
    pub filename: String,
    pub url: String,
    pub filter_date: bool,
    pub from_date: Option<NaiveDate>,
    pub to_date: Option<NaiveDate>,
    pub filter_type: bool,
    pub kind: String,
    pub filter_host: bool,
    pub host: String,
    pub filter_favorites: bool,
    pub search_in_tags: bool,
}

impl HistoryFilter {
    pub fn new() -> Self {
        Self { search_in_tags: true, ..Default::default() }
    }

    /// The indexes of the items that pass the filter (`ApplyFilter`).
    pub fn apply(&self, items: &[HistoryItem]) -> Vec<usize> {
        let name = (!self.filename.is_empty()).then(|| Wildcard::new(&self.filename));
        let url: String = folded(&self.url).collect();
        let host: String = folded(&self.host).collect();
        // One buffer for every item's lowered host and URL, not two new strings per item and keystroke.
        let lowered = std::cell::RefCell::new(String::new());
        let contains = |text: &str, needle: &str| {
            let mut buffer = lowered.borrow_mut();
            fold_into(text, &mut buffer);
            buffer.contains(needle)
        };
        let matches = |item: &HistoryItem| -> bool {
            if self.filter_favorites && !item.favorite() {
                return false;
            }
            if self.filter_type && !self.kind.is_empty() && !item.kind.eq_ignore_ascii_case(&self.kind) {
                return false;
            }
            if self.filter_host && !host.is_empty() && !contains(&item.host, &host) {
                return false;
            }
            if let Some(w) = &name {
                let in_name = w.is_match(&item.file_name);
                let in_tags = self.search_in_tags && item.tags.values().flatten().any(|v| !v.is_empty() && w.is_match(v));
                if !in_name && !in_tags {
                    return false;
                }
            }
            if !url.is_empty() && !contains(&item.url, &url) {
                return false;
            }
            if self.filter_date {
                // The day in the system time zone, the day the History window shows for the item.
                let Some(date) = item.date_time.map(|d| d.with_timezone(&chrono::Local).date_naive()) else { return false };
                if self.from_date.is_some_and(|f| date < f) || self.to_date.is_some_and(|t| date > t) {
                    return false;
                }
            }
            true
        };
        items.iter().enumerate().filter(|(_, item)| matches(item)).map(|(i, _)| i).collect()
    }
}

/// The distinct process names of the items, sorted (`HistoryHelpers.GetProcessNames`).
pub fn process_names(items: &[HistoryItem]) -> Vec<String> {
    distinct_sorted(items.iter().filter_map(|i| i.process_name()))
}

/// Distinct (ignoring case) non-blank values, sorted ignoring case.
pub fn distinct_sorted<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = values
        .filter(|v| !v.trim().is_empty())
        .filter(|v| seen.insert(v.to_lowercase()))
        .map(str::to_string)
        .collect();
    out.sort_by_key(|v| v.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(Wildcard::new("sam").is_match("Sample_01.png"));
        assert!(Wildcard::new("s*png").is_match("Sample_01.png"));
        assert!(Wildcard::new("_0?.").is_match("Sample_01.png"));
        assert!(!Wildcard::new("_0?.j").is_match("Sample_01.png"));
        assert!(Wildcard::new("").is_match("x") && Wildcard::new("").is_match(""));
        assert!(!Wildcard::new("sample_02").is_match("Sample_01.png"));
        assert!(Wildcard::new("*").is_match(""));
        // The last sigma of a Greek word is written another way in lower case.
        for pattern in ["ΟΔΟΣ", "οδος", "ΟΔΟΣ*png"] {
            assert!(Wildcard::new(pattern).is_match("ΟΔΟΣ 5.png"), "{pattern}");
        }
        assert!(Wildcard::new("οδος").is_match("ΟΔΟΣΗΜΑ"));
    }

    #[test]
    fn filters() {
        let mut items = vec![
            HistoryItem { file_name: "a.png".into(), kind: "Image".into(), host: "Imgur".into(), url: "https://i.example/a.png".into(), ..Default::default() },
            HistoryItem { file_name: "b.txt".into(), kind: "Text".into(), ..Default::default() },
        ];
        items[1].tags.insert("WindowTitle".into(), Some("Notepad".into()));
        let mut f = HistoryFilter::new();
        f.filename = "note".into();
        assert_eq!(f.apply(&items), vec![1]);
        f.search_in_tags = false;
        assert!(f.apply(&items).is_empty());
        let mut f = HistoryFilter::new();
        f.filter_type = true;
        f.kind = "image".into();
        assert_eq!(f.apply(&items), vec![0]);
        let mut f = HistoryFilter::new();
        f.filter_favorites = true;
        items[1].set_favorite(true);
        assert_eq!(f.apply(&items), vec![1]);
        // Favorites combine with the search text instead of replacing it: the history window sets both.
        f.filename = "note".into();
        assert_eq!(f.apply(&items), vec![1]);
        f.filename = "a.png".into();
        assert!(f.apply(&items).is_empty());
    }
}
