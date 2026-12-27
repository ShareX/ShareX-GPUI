//! The lines of an FTP folder listing, as FluentFTP reads them for the C# app: `MLSD`'s facts, and `LIST` in the Unix
//! and DOS formats with what servers do to them (names of owners with spaces, no group, ISO dates, years of four digits,
//! times of 24 hours). An entry whose size or date cannot be read is still an entry.

use crate::remote_storage::is_browsable_name;
use chrono::{DateTime, Datelike, Days, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};

/// What a listing line says, `.` and `..` already left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<DateTime<FixedOffset>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    File,
    Directory,
    Link,
}

fn entry(name: &str, kind: EntryKind, size: Option<u64>, modified: Option<NaiveDateTime>) -> Option<Entry> {
    let modified = modified.map(|m| m.and_utc().fixed_offset());
    (!name.is_empty() && is_browsable_name(name)).then(|| Entry { name: name.into(), kind, size: size.unwrap_or(0), modified })
}

/// An `MLSD` line (`type=file;size=42;modify=20260102030405; name`): the folder's own (`cdir`) and parent (`pdir`)
/// entries are left out.
pub(crate) fn parse_mlsd_line(line: &str) -> Option<Entry> {
    // The facts end with a semicolon and a space; the values of some have spaces.
    let (facts, name) = line.split_once("; ").or_else(|| line.split_once(' '))?;
    let fact = |name: &str| facts.split(';').filter_map(|f| f.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v);
    let kind = fact("type").unwrap_or_default().to_ascii_lowercase();
    let kind = match kind.as_str() {
        "cdir" | "pdir" => return None,
        "dir" => EntryKind::Directory,
        // `link`, `OS.unix=symlink`, `OS.unix=slink:/target`.
        kind if kind.contains("link") => EntryKind::Link,
        _ => EntryKind::File,
    };
    // `YYYYMMDDHHMMSS`, and a fraction after it.
    let modified = fact("modify").and_then(|m| NaiveDateTime::parse_from_str(m.get(..14)?, "%Y%m%d%H%M%S").ok());
    entry(name, kind, fact("size").and_then(|s| s.parse().ok()), modified)
}

/// A `LIST` line, in the Unix or the DOS format; `today` gives a date without a year its year. Lines that are neither
/// (`total 12`) are left out.
pub(crate) fn parse_list_line(line: &str, today: NaiveDate) -> Option<Entry> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.starts_with(|c: char| c.is_ascii_digit()) { parse_dos_line(line) } else { parse_unix_line(line, today) }
}

/// The words of a line, each with the position after it.
fn words(line: &str) -> Vec<(&str, usize)> {
    let start = line.as_ptr() as usize;
    line.split(' ').filter(|w| !w.is_empty()).map(|w| (w, w.as_ptr() as usize - start + w.len())).collect()
}

/// `10-19-20  03:19PM       <DIR>          name` and `10-19-2020  15:19    1,234 name`.
fn parse_dos_line(line: &str) -> Option<Entry> {
    let words = words(line);
    let &[(date, _), (time, _), (size, end), _, ..] = words.as_slice() else { return None };
    let mut parts = date.split(['-', '/']).map(|p| p.parse::<u32>());
    let (Some(Ok(month)), Some(Ok(day)), Some(Ok(year)), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return None };
    // Two digits are the years from 1950 to 2049, as .NET takes them.
    let year = match year {
        0..50 => 2000 + year,
        50..100 => 1900 + year,
        _ => year,
    };
    let modified = NaiveDate::from_ymd_opt(year as i32, month, day).zip(parse_time(time)).map(|(date, time)| date.and_time(time));
    let kind = match size.to_ascii_uppercase().as_str() {
        "<DIR>" => EntryKind::Directory,
        // `<JUNCTION>`, `<SYMLINKD>`.
        kind if kind.starts_with('<') => EntryKind::Link,
        _ => EntryKind::File,
    };
    entry(line[end..].trim_start_matches(' '), kind, size.replace([',', '.'], "").parse().ok(), modified)
}

/// `13:05`, `1:05`, `13:05:59` or `01:05PM`.
fn parse_time(text: &str) -> Option<NaiveTime> {
    let upper = text.to_ascii_uppercase();
    let (time, afternoon) = match (upper.strip_suffix("AM"), upper.strip_suffix("PM")) {
        (Some(time), _) => (time, Some(false)),
        (_, Some(time)) => (time, Some(true)),
        _ => (upper.as_str(), None),
    };
    let mut parts = time.split(':').map(|p| p.parse::<u32>().ok());
    let (hour, minute) = (parts.next()??, parts.next()??);
    let hour = match afternoon {
        Some(afternoon) => hour % 12 + if afternoon { 12 } else { 0 },
        None => hour,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// `-rw-r--r-- 1 user group 1234 Nov 5 13:46 name`. What is between the permissions and the size differs between
/// servers and may have spaces, so the size is found by the date after it.
fn parse_unix_line(line: &str, today: NaiveDate) -> Option<Entry> {
    let words = words(line);
    let permissions = words.first()?.0;
    let kind = match permissions.as_bytes()[0] {
        b'd' => EntryKind::Directory,
        b'l' => EntryKind::Link,
        b'-' | b'b' | b'c' | b'p' | b's' | b'D' => EntryKind::File,
        _ => return None,
    };
    if permissions.len() < 10 || !permissions.get(1..10)?.bytes().all(|b| b"rwxsStTlL-".contains(&b)) {
        return None;
    }
    let (size, end, modified) = (1..words.len().saturating_sub(1)).find_map(|i| {
        let size = words[i].0;
        if !size.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let word = |n: usize| words.get(i + n).map(|(word, _)| *word);
        let (length, modified) = unix_date(word(1)?, word(2)?, word(3), today)?;
        Some((size, words[i + length].1, modified))
    })?;
    // Some servers put more than one space before the name.
    let name = line[end..].trim_start_matches(' ');
    let name = if kind == EntryKind::Link { name.split_once(" -> ").map_or(name, |(name, _)| name) } else { name };
    entry(name, kind, size.parse().ok(), modified)
}

/// The date that starts with these words and how many of them it has: `Nov 5 13:46`, `Nov 5 2020`, `5 Nov 2020` or
/// `2020-11-05 13:46`.
fn unix_date(first: &str, second: &str, third: Option<&str>, today: NaiveDate) -> Option<(usize, Option<NaiveDateTime>)> {
    if let Ok(date) = NaiveDate::parse_from_str(first, "%Y-%m-%d") {
        return Some((2, Some(date.and_time(parse_time(second)?))));
    }
    let (month, day) = match (month(first), month(second)) {
        (Some(month), _) => (month, second),
        (None, Some(month)) => (month, first),
        _ => return None,
    };
    let (day, year_or_time) = (day.parse::<u32>().ok().filter(|d| (1..=31).contains(d))?, third?);
    if let Some(time) = parse_time(year_or_time) {
        // Without a year it is the last one there was: the server's clock may be up to a day ahead.
        let tomorrow = today.checked_add_days(Days::new(1)).unwrap_or(today);
        let date = [today.year(), today.year() - 1].into_iter().filter_map(|y| NaiveDate::from_ymd_opt(y, month, day)).find(|d| *d <= tomorrow);
        return Some((3, date.map(|d| d.and_time(time))));
    }
    let year = year_or_time.parse::<i32>().ok().filter(|y| (1900..10_000).contains(y))?;
    Some((3, NaiveDate::from_ymd_opt(year, month, day).map(|d| d.and_time(NaiveTime::MIN))))
}

fn month(text: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    MONTHS.iter().position(|m| m.eq_ignore_ascii_case(text)).map(|i| i as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(line: &str) -> String {
        let today = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        parse_list_line(line, today).map_or_else(String::new, |e| {
            format!("{:?} {} {} {}", e.kind, e.size, e.modified.map(|m| m.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default(), e.name)
        })
    }

    #[test]
    fn mlsd_lines_leave_out_the_folder_itself_and_its_parent() {
        assert_eq!(parse_mlsd_line("type=cdir;modify=20260101000000; /pub"), None);
        assert_eq!(parse_mlsd_line("type=pdir;modify=20260101000000; /"), None);
        let dir = parse_mlsd_line("Type=dir;Modify=20260102030405.123; pics").unwrap();
        assert_eq!((dir.name.as_str(), dir.kind), ("pics", EntryKind::Directory));
        assert_eq!(dir.modified.unwrap().to_rfc3339(), "2026-01-02T03:04:05+00:00");
        let file = parse_mlsd_line("type=file;size=42;modify=bad; a; b.png").unwrap();
        assert_eq!((file.name.as_str(), file.kind, file.size, file.modified), ("a; b.png", EntryKind::File, 42, None));
        assert_eq!(parse_mlsd_line("type=OS.unix=slink:/a b;size=4; ln").unwrap().kind, EntryKind::Link);
        assert_eq!(parse_mlsd_line("type=dir;  a").unwrap().name, " a");
        assert_eq!(parse_mlsd_line("type=dir; .."), None);
        assert_eq!(parse_mlsd_line(""), None);
    }

    #[test]
    fn unix_lines_are_read_whatever_is_before_the_size() {
        assert_eq!(list("-rw-r--r-- 1 user group 1234 Nov 5 13:46 example.txt"), "File 1234 2025-11-05 13:46 example.txt");
        assert_eq!(list("-rw-r--r-- 1 user group 1234 Mar 11 1:46 a  b.txt\r"), "File 1234 2026-03-11 01:46 a  b.txt");
        assert_eq!(list("drwxr-xr-x+ 12 DOMAIN\\my user the group  0 Nov  5  2020 folder"), "Directory 0 2020-11-05 00:00 folder");
        assert_eq!(list("-rw-r--r--@ 3 99999999999 2024-07-04 05:27 Jan 1 2020"), "File 99999999999 2024-07-04 05:27 Jan 1 2020");
        assert_eq!(list("-rwsr-xr-x 1 owner 17 8 Aug 2017 5 files"), "File 17 2017-08-08 00:00 5 files");
        assert_eq!(list("lrwxrwxrwx 1 u g 4 Nov 5 2020 link -> folder"), "Link 4 2020-11-05 00:00 link");
        assert_eq!(list("crw-rw-rw- 1 root root 1, 3 Feb 29 2023 null"), "File 3  null");
        for line in ["total 12", "", "drwxr-xr-x 2 user group 4096 Nov 5 2020 ..", "-rw-r--r-- 1 user group 12", "dir listing follows", "-rw-r--r-- 1 u g 1 Nov 5 2020"] {
            assert_eq!(list(line), "", "{line}");
        }
    }

    #[test]
    fn dos_lines_are_read_with_either_year_and_clock() {
        assert_eq!(list("10-19-20  03:19PM       <DIR>          pub"), "Directory 0 2020-10-19 15:19 pub");
        assert_eq!(list("10-19-2020  15:19                1,234 a b.txt"), "File 1234 2020-10-19 15:19 a b.txt");
        assert_eq!(list("01-02-99  12:05AM           4294967296 é.png"), "File 4294967296 1999-01-02 00:05 é.png");
        assert_eq!(list("01-02-2024  12:05    <JUNCTION>     link"), "Link 0 2024-01-02 12:05 link");
        assert_eq!(list("226 Transfer complete."), "");
    }
}
