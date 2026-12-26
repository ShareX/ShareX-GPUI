//! The emoji catalog (`EmojiCatalogService`, `EmojiCatalogEntry`): every emoji with its name, group and search
//! keywords, from the C# app's `emoji-catalog.json`.

use serde::Deserialize;
use std::sync::OnceLock;

/// The catalog file of the C# app, compiled in.
const CATALOG_JSON: &str = include_str!("../assets/emoji-catalog.json");

/// The groups in the order they are offered; groups not listed follow by name (`OrderedGroups`).
const ORDERED_GROUPS: &[&str] =
    &["Smileys & Emotion", "People & Body", "Animals & Nature", "Food & Drink", "Travel & Places", "Activities", "Objects", "Symbols", "Flags"];

#[derive(Debug, Deserialize)]
pub struct EmojiEntry {
    pub name: String,
    pub group: String,
    /// Code points as hex, separated by spaces (`1f44b 1f3fd`).
    pub unicode: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Name, group and keywords in lowercase, for substring search (`BuildSearchIndex`).
    #[serde(skip)]
    search_index: String,
    /// The name in lowercase, worked out once rather than on every keystroke of a search.
    #[serde(skip)]
    name_lower: String,
}

impl EmojiEntry {
    /// [`EmojiEntry::normalized_search_score`] of a search as it is typed.
    #[cfg(test)]
    pub fn search_score(&self, search: &str) -> Option<u8> {
        self.normalized_search_score(&search.trim().to_lowercase())
    }

    /// How well the entry matches `search`, which is trimmed and in lower case; lower is better, `None` for no match
    /// (`GetSearchScore`): 0 the name is the search, 1 the name starts with it, 2 a keyword starts with it, 3 the name,
    /// group or a keyword contains it.
    fn normalized_search_score(&self, search: &str) -> Option<u8> {
        if search.is_empty() {
            return None;
        }
        let name = &self.name_lower;
        if name == search {
            Some(0)
        } else if name.starts_with(search) {
            Some(1)
        } else if self.keywords.iter().any(|k| k.starts_with(search)) {
            Some(2)
        } else if self.search_index.contains(search) {
            Some(3)
        } else {
            None
        }
    }
}

/// Every emoji, in catalog order. Parsed on first use.
pub fn catalog() -> &'static [EmojiEntry] {
    static CATALOG: OnceLock<Vec<EmojiEntry>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut entries: Vec<EmojiEntry> = serde_json::from_str(CATALOG_JSON).unwrap_or_else(|e| {
            log::warn!("cannot read the emoji catalog: {e}");
            Vec::new()
        });
        for e in &mut entries {
            let mut index = format!("{} {} {} {}", e.name, e.group, e.name, e.group);
            for k in &e.keywords {
                index.push(' ');
                index.push_str(k);
            }
            e.search_index = index.to_lowercase();
            e.name_lower = e.name.to_lowercase();
            // Only searched, never shown: kept in lowercase.
            for k in &mut e.keywords {
                *k = k.to_lowercase();
            }
        }
        entries
    })
}

/// The groups that have emoji, in display order (`GetGroups`).
pub fn groups() -> &'static [String] {
    static GROUPS: OnceLock<Vec<String>> = OnceLock::new();
    GROUPS.get_or_init(|| {
        let mut present: Vec<&str> = catalog().iter().map(|e| e.group.as_str()).collect();
        present.sort_unstable();
        present.dedup();
        let mut out: Vec<String> = ORDERED_GROUPS.iter().filter(|g| present.contains(g)).map(|g| g.to_string()).collect();
        out.extend(present.iter().filter(|g| !ORDERED_GROUPS.contains(g)).map(|g| g.to_string()));
        out
    })
}

/// The emoji of `group` matching `search`, as indexes into [`catalog`], best matches first; the whole group when the
/// search is empty (`BuildQueryResult`). Also returns how many emoji the group has.
pub fn query(group: &str, search: &str) -> (Vec<usize>, usize) {
    let in_group: Vec<usize> = catalog().iter().enumerate().filter(|(_, e)| e.group == group).map(|(i, _)| i).collect();
    let count = in_group.len();
    if search.trim().is_empty() {
        return (in_group, count);
    }
    // The search is trimmed and lowered once, not once per entry.
    let search = search.trim().to_lowercase();
    let mut scored: Vec<(u8, usize)> = in_group.into_iter().filter_map(|i| catalog()[i].normalized_search_score(&search).map(|s| (s, i))).collect();
    // Stable, so equal scores keep catalog order.
    scored.sort_by_key(|&(s, _)| s);
    (scored.into_iter().map(|(_, i)| i).collect(), count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads_with_ordered_groups() {
        assert!(catalog().len() > 1500);
        assert_eq!(groups()[0], "Smileys & Emotion");
        assert_eq!(groups().last().map(String::as_str), Some("Flags"));
        assert_eq!(catalog()[0].unicode, "1f600");
        assert_eq!(catalog()[0].name, "grinning face");
    }

    #[test]
    fn empty_search_lists_the_group() {
        let (all, count) = query("Smileys & Emotion", "  ");
        assert_eq!(all.len(), count);
        assert!(all.iter().all(|&i| catalog()[i].group == "Smileys & Emotion"));
        assert_eq!(query("No such group", "").1, 0);
    }

    #[test]
    fn search_ranks_name_then_keywords_then_text() {
        let (hits, _) = query("Smileys & Emotion", "grinning face");
        assert_eq!(catalog()[hits[0]].name, "grinning face", "exact name first");
        assert!(hits.iter().skip(1).all(|&i| catalog()[i].name != "grinning face"));
        let (hits, _) = query("Smileys & Emotion", "GRIN");
        assert!(!hits.is_empty());
        // Searching stays inside the group.
        assert!(hits.iter().all(|&i| catalog()[i].group == "Smileys & Emotion"));
        assert!(query("Smileys & Emotion", "zzzzqq").0.is_empty());
    }

    #[test]
    fn scores_follow_the_csharp_order() {
        let e = EmojiEntry {
            name: "Red Heart".into(),
            group: "Smileys & Emotion".into(),
            unicode: "2764 fe0f".into(),
            keywords: vec!["love".into()],
            search_index: "red heart smileys & emotion red heart smileys & emotion love".into(),
            name_lower: "red heart".into(),
        };
        assert_eq!(e.search_score("red heart"), Some(0));
        assert_eq!(e.search_score("red"), Some(1));
        assert_eq!(e.search_score("lo"), Some(2));
        assert_eq!(e.search_score("emotion"), Some(3));
        assert_eq!(e.search_score("cat"), None);
        assert_eq!(e.search_score(" "), None);
    }
}
