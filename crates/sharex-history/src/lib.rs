//! Task history (`ShareX.HistoryLib`): `History.db`, a SQLite database with the same table and value formats as
//! ShareX, so both read each other's history.

use anyhow::Result;
use chrono::{DateTime, FixedOffset, Local};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;
use std::path::Path;

pub mod dashboard;
pub mod filter;
pub mod stats;

pub use filter::{HistoryFilter, Wildcard};

/// Copies the history database at `db` to a new file `out` through SQLite itself (`VACUUM INTO`), so the copy is one
/// consistent database even while ShareX has the history open and writes to it, which a plain file copy of a live
/// database is not. `out` must not exist.
pub fn snapshot(db: &Path, out: &Path) -> Result<()> {
    let connection = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(std::time::Duration::from_millis(5000))?;
    connection.execute("VACUUM INTO ?1", [out.to_string_lossy().as_ref()])?;
    Ok(())
}

/// One history entry (`HistoryItem`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistoryItem {
    pub id: i64,
    pub file_name: String,
    pub file_path: String,
    pub date_time: Option<DateTime<FixedOffset>>,
    /// The data type: `Image`, `Text`, `File`, `URL`.
    pub kind: String,
    /// The uploader's name.
    pub host: String,
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub shortened_url: String,
    /// `WindowTitle`, `ProcessName`, `Favorite`, `Tag`, `OCR`.
    pub tags: BTreeMap<String, Option<String>>,
}

impl HistoryItem {
    pub fn window_title(&self) -> Option<&str> {
        self.tags.get("WindowTitle").and_then(|v| v.as_deref())
    }

    pub fn process_name(&self) -> Option<&str> {
        self.tags.get("ProcessName").and_then(|v| v.as_deref())
    }

    pub fn favorite(&self) -> bool {
        self.tags.contains_key("Favorite")
    }

    pub fn set_favorite(&mut self, favorite: bool) {
        if favorite {
            self.tags.insert("Favorite".into(), None);
        } else {
            self.tags.remove("Favorite");
        }
    }

    pub fn tag(&self) -> Option<&str> {
        self.tags.get("Tag").and_then(|v| v.as_deref())
    }

    pub fn set_tag(&mut self, tag: &str) {
        if tag.is_empty() {
            self.tags.remove("Tag");
        } else {
            self.tags.insert("Tag".into(), Some(tag.into()));
        }
    }
}

/// .NET's round-trip format (`DateTime.ToString("o")`) for local times: 7 fraction digits and the UTC offset.
pub fn format_date(date: &DateTime<FixedOffset>) -> String {
    use chrono::Timelike;
    // chrono has no 7-digit fraction; .NET ticks are 100 ns.
    let ticks = date.nanosecond() % 1_000_000_000 / 100;
    format!("{}.{ticks:07}{}", date.format("%Y-%m-%dT%H:%M:%S"), date.format("%:z"))
}

fn parse_date(text: &str) -> Option<DateTime<FixedOffset>> {
    if let Ok(d) = DateTime::parse_from_rfc3339(text) {
        return Some(d);
    }
    // Without an offset (`DateTimeKind.Unspecified`) the time is local. A time in the hour a clock change repeats is
    // the first of the two rather than no date at all.
    let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    naive.and_local_timezone(Local).earliest().map(|d| d.fixed_offset())
}

pub fn now() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}

/// `HistoryManagerSQLite`.
pub struct History {
    connection: Connection,
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_millis(5000))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS History (
    Id INTEGER PRIMARY KEY AUTOINCREMENT,
    FileName TEXT,
    FilePath TEXT,
    DateTime TEXT,
    Type TEXT,
    Host TEXT,
    URL TEXT,
    ThumbnailURL TEXT,
    DeletionURL TEXT,
    ShortenedURL TEXT,
    Tags TEXT
);",
        )?;
        Ok(Self { connection })
    }

    pub fn load(&self) -> Result<Vec<HistoryItem>> {
        let mut stmt = self
            .connection
            .prepare("SELECT Id, FileName, FilePath, DateTime, Type, Host, URL, ThumbnailURL, DeletionURL, ShortenedURL, Tags FROM History;")?;
        let text = |row: &rusqlite::Row, i: usize| -> String { row.get::<_, Option<String>>(i).ok().flatten().unwrap_or_default() };
        let items = stmt
            .query_map([], |row| {
                let tags: BTreeMap<String, Option<String>> = serde_json::from_str(&text(row, 10)).ok().unwrap_or_default();
                Ok(HistoryItem {
                    id: row.get(0)?,
                    file_name: text(row, 1),
                    file_path: text(row, 2),
                    date_time: parse_date(&text(row, 3)),
                    kind: text(row, 4),
                    host: text(row, 5),
                    url: text(row, 6),
                    thumbnail_url: text(row, 7),
                    deletion_url: text(row, 8),
                    shortened_url: text(row, 9),
                    tags,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(items)
    }

    fn values(item: &HistoryItem) -> [Option<String>; 10] {
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
        [
            opt(&item.file_name),
            opt(&item.file_path),
            item.date_time.as_ref().map(format_date),
            opt(&item.kind),
            opt(&item.host),
            opt(&item.url),
            opt(&item.thumbnail_url),
            opt(&item.deletion_url),
            opt(&item.shortened_url),
            (!item.tags.is_empty()).then(|| serde_json::to_string(&item.tags).unwrap_or_default()),
        ]
    }

    /// Adds items and sets their ids.
    pub fn append(&mut self, items: &mut [HistoryItem]) -> Result<()> {
        let tx = self.connection.transaction()?;
        for item in items.iter_mut() {
            let v = Self::values(item);
            tx.execute(
                "INSERT INTO History (FileName, FilePath, DateTime, Type, Host, URL, ThumbnailURL, DeletionURL, ShortenedURL, Tags)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10);",
                params![v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9]],
            )?;
            item.id = tx.last_insert_rowid();
        }
        tx.commit()?;
        Ok(())
    }

    pub fn edit(&mut self, item: &HistoryItem) -> Result<()> {
        self.edit_many(std::slice::from_ref(item))
    }

    /// Saves several edited items in one transaction (Favorite on a selection). An item without a date keeps the
    /// stored one, so a date this version could not read is not erased by an edit.
    pub fn edit_many(&mut self, items: &[HistoryItem]) -> Result<()> {
        let tx = self.connection.transaction()?;
        for item in items {
            let v = Self::values(item);
            tx.execute(
                "UPDATE History SET FileName = ?1, FilePath = ?2, DateTime = COALESCE(?3, DateTime), Type = ?4, Host = ?5, URL = ?6, ThumbnailURL = ?7,
                 DeletionURL = ?8, ShortenedURL = ?9, Tags = ?10 WHERE Id = ?11;",
                params![v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], item.id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.connection.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM History WHERE Id = ?1;", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_of_an_open_database_is_a_readable_copy() {
        let dir = std::env::temp_dir().join(format!("sharex-history-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = History::open(&dir.join("History.db")).unwrap();
        let mut item = HistoryItem { file_name: "a.png".into(), kind: "Image".into(), date_time: Some(now()), ..Default::default() };
        h.append(std::slice::from_mut(&mut item)).unwrap();
        snapshot(&dir.join("History.db"), &dir.join("copy.db")).unwrap();
        // The copy has the entry and stands on its own.
        let copy = History::open(&dir.join("copy.db")).unwrap().load().unwrap();
        assert_eq!(copy.len(), 1);
        assert_eq!(copy[0].file_name, "a.png");
        // An existing target is refused rather than merged into.
        assert!(snapshot(&dir.join("History.db"), &dir.join("copy.db")).is_err());
        drop(h);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_edit_keeps_a_date_that_could_not_be_read() {
        let path = std::env::temp_dir().join(format!("sharex-history-unread-date-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut h = History::open(&path).unwrap();
        h.connection.execute("INSERT INTO History (FileName, DateTime) VALUES ('a.png', 'not a date');", []).unwrap();
        let mut item = h.load().unwrap().remove(0);
        assert!(item.date_time.is_none());
        item.set_favorite(true);
        h.edit(&item).unwrap();
        let stored: String = h.connection.query_row("SELECT DateTime FROM History WHERE Id = ?1;", params![item.id], |r| r.get(0)).unwrap();
        assert_eq!(stored, "not a date");
        drop(h);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn round_trip() {
        let path = std::env::temp_dir().join(format!("sharex-history-{}.db", std::process::id()));
        let mut h = History::open(&path).unwrap();
        let mut item = HistoryItem {
            file_name: "a.png".into(),
            file_path: "C:\\a.png".into(),
            date_time: Some(now()),
            kind: "Image".into(),
            ..Default::default()
        };
        item.tags.insert("WindowTitle".into(), Some("Notepad".into()));
        item.set_favorite(true);
        h.append(std::slice::from_mut(&mut item)).unwrap();
        assert!(item.id > 0);
        let loaded = h.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].window_title(), Some("Notepad"));
        assert!(loaded[0].favorite());
        assert_eq!(loaded[0].date_time.map(|d| d.timestamp()), item.date_time.map(|d| d.timestamp()));
        h.delete(&[item.id]).unwrap();
        assert!(h.load().unwrap().is_empty());
        drop(h);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn dates_like_dotnet() {
        let d = DateTime::parse_from_rfc3339("2026-11-19T01:43:12.1234567+02:00").unwrap();
        assert_eq!(format_date(&d), "2026-11-19T01:43:12.1234567+02:00");
        assert!(parse_date("2025-01-02T03:04:05.1230000").is_some());
    }

    /// A local time with no offset that falls in a repeated hour (an ambiguous one) still has a date.
    #[test]
    fn an_ambiguous_local_time_keeps_its_date() {
        use chrono::TimeZone;
        // A half hour inside this zone's fall-back hour of 2025, when it has one (a zone without clock changes has none).
        let start = chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        let ambiguous = (0..365 * 24)
            .map(|h| start + chrono::Duration::hours(h) + chrono::Duration::minutes(30))
            .find(|t| matches!(Local.from_local_datetime(t), chrono::LocalResult::Ambiguous(..)));
        if let Some(t) = ambiguous {
            assert!(parse_date(&t.format("%Y-%m-%dT%H:%M:%S%.f").to_string()).is_some());
        }
    }
}
