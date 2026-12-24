//! The history of ShareX versions before the database: `History.json`, whose entries move into `History.db`
//! (`SettingManager.MigrateHistoryFile`, `HistoryManagerJSON`).

use crate::{parse_date, History, HistoryItem};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

/// Moves the entries of `json` into the database `db`, unless there is one already, and the file into `backup`. Whether
/// there was such a file.
///
/// The entries are read before the database is made, and a database that could not take them is deleted: the C# app
/// would find it at the next start, and put the file away with nothing taken from it.
pub fn migrate(json: &Path, db: &Path, backup: &Path) -> Result<bool> {
    if !json.is_file() {
        return Ok(false);
    }
    if !db.exists() {
        let text = std::fs::read(json).with_context(|| format!("reading {}", json.display()))?;
        let mut items = read(&String::from_utf8_lossy(&text)).with_context(|| format!("reading {}", json.display()))?;
        let mut added = History::open(db);
        let result = match &mut added {
            Ok(history) => history.append(&mut items),
            Err(e) => Err(anyhow::anyhow!("{e:#}")),
        };
        if let Err(e) = result {
            drop(added);
            let _ = std::fs::remove_file(db);
            return Err(e).with_context(|| format!("writing {}", db.display()));
        }
    }
    let name = json.file_name().context("the file has no name")?;
    std::fs::create_dir_all(backup)?;
    // Over one that is there already, on every system.
    std::fs::rename(json, backup.join(name)).with_context(|| format!("moving {} to {}", json.display(), backup.display()))?;
    Ok(true)
}

/// The entries of a `History.json`: objects with commas between them, without the brackets of an array, oldest first.
/// A file that is cut off or damaged gives those before the damage; an error only when there are none.
fn read(text: &str) -> Result<Vec<HistoryItem>> {
    let separators = |c: char| c == ',' || c.is_whitespace();
    let mut rest = text.trim_start_matches('\u{FEFF}').trim_start_matches(separators);
    let mut items = Vec::new();
    while !rest.is_empty() {
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        match values.next() {
            Some(Ok(value)) => items.extend(item(&value)),
            Some(Err(e)) if items.is_empty() => return Err(e.into()),
            _ => break,
        }
        rest = rest[values.byte_offset()..].trim_start_matches(separators);
    }
    Ok(items)
}

fn item(value: &Value) -> Option<HistoryItem> {
    let object = value.as_object()?;
    let text = |name: &str| object.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    let tags = object.get("Tags").and_then(Value::as_object);
    Some(HistoryItem {
        id: 0,
        file_name: text("FileName"),
        file_path: text("FilePath"),
        date_time: parse_date(&text("DateTime")),
        kind: text("Type"),
        host: text("Host"),
        url: text("URL"),
        thumbnail_url: text("ThumbnailURL"),
        deletion_url: text("DeletionURL"),
        shortened_url: text("ShortenedURL"),
        tags: tags.into_iter().flatten().map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned))).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two entries as `HistoryManagerJSON.Append` wrote them.
    const TWO: &str = "{\r\n  \"FileName\": \"a.png\",\r\n  \"FilePath\": \"C:\\\\a.png\",\r\n  \"DateTime\": \"2021-10-25T12:34:56.1234567+03:00\",\r\n  \"Type\": \"Image\",\r\n  \"Host\": \"Imgur\",\r\n  \"URL\": \"https://i.example/a.png\",\r\n  \"Tags\": {\r\n    \"WindowTitle\": \"Notepad\",\r\n    \"Favorite\": null\r\n  }\r\n},\r\n{\r\n  \"FileName\": \"b.txt\",\r\n  \"DateTime\": \"2019-01-02T03:04:05\",\r\n  \"Type\": \"Text\"\r\n}";

    #[test]
    fn the_old_file_moves_into_a_new_database_once() {
        let dir = sharex_test_support::temp_dir("history-json");
        let (json, db, backup) = (dir.join("History.json"), dir.join("History.db"), dir.join("Backup"));
        assert!(!migrate(&json, &db, &backup).unwrap());
        assert!(!db.exists());

        std::fs::write(&json, format!("\u{FEFF}{TWO}")).unwrap();
        assert!(migrate(&json, &db, &backup).unwrap());
        assert!(!json.exists());
        assert_eq!(std::fs::read_to_string(backup.join("History.json")).unwrap(), format!("\u{FEFF}{TWO}"));
        let items = History::open(&db).unwrap().load().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].file_name.as_str(), items[0].file_path.as_str(), items[0].host.as_str()), ("a.png", "C:\\a.png", "Imgur"));
        assert_eq!(items[0].url, "https://i.example/a.png");
        assert_eq!(items[0].date_time.map(|d| crate::format_date(&d)).as_deref(), Some("2021-10-25T12:34:56.1234567+03:00"));
        assert_eq!(items[0].window_title(), Some("Notepad"));
        assert!(items[0].favorite());
        assert_eq!((items[1].file_name.as_str(), items[1].kind.as_str()), ("b.txt", "Text"));
        assert!(items[1].date_time.is_some() && items[1].tags.is_empty());

        // With a database there, the file is only put away.
        std::fs::write(&json, TWO).unwrap();
        assert!(migrate(&json, &db, &backup).unwrap());
        assert!(!json.exists());
        assert_eq!(History::open(&db).unwrap().load().unwrap().len(), 2);
    }

    #[test]
    fn a_damaged_file_gives_what_can_be_read() {
        assert_eq!(read("").unwrap(), []);
        assert_eq!(read(" ,\r\n").unwrap(), []);
        assert_eq!(read(&TWO[..TWO.len() - 5]).unwrap().len(), 1);
        assert_eq!(read(&format!("{TWO},\r\n")).unwrap().len(), 2);
        assert!(read("not a history").is_err());

        // Nothing is taken from it or lost: the file stays, and no database is made.
        let dir = sharex_test_support::temp_dir("history-json-damaged");
        let (json, db) = (dir.join("History.json"), dir.join("History.db"));
        std::fs::write(&json, "not a history").unwrap();
        assert!(migrate(&json, &db, &dir.join("Backup")).is_err());
        assert!(json.exists() && !db.exists());
    }
}
