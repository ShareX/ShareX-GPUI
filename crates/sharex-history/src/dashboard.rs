//! `HistoryStats`: everything the Stats window shows, counted from the history items.

use crate::HistoryItem;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, Timelike, Weekday};
use std::collections::{BTreeMap, HashMap};

const TOP_ENTRY_COUNT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatsKind {
    Image,
    Recording,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsFilter {
    #[default]
    All,
    Images,
    Recordings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub images: usize,
    pub recordings: usize,
    pub other: usize,
}

impl Tally {
    pub fn total(&self) -> usize {
        self.images + self.recordings + self.other
    }

    pub fn add(&mut self, kind: StatsKind) {
        match kind {
            StatsKind::Image => self.images += 1,
            StatsKind::Recording => self.recordings += 1,
            StatsKind::Other => self.other += 1,
        }
    }

    pub fn get(&self, filter: StatsFilter) -> usize {
        match filter {
            StatsFilter::Images => self.images,
            StatsFilter::Recordings => self.recordings,
            StatsFilter::All => self.total(),
        }
    }

    pub fn count(&self, kind: StatsKind) -> usize {
        match kind {
            StatsKind::Image => self.images,
            StatsKind::Recording => self.recordings,
            StatsKind::Other => self.other,
        }
    }
}

/// A named count; an empty name is the "other" entry that folds the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsEntry {
    pub name: String,
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct HistoryStats {
    pub today: NaiveDate,
    pub first_day_of_week: Weekday,
    pub total: Tally,
    pub daily: BTreeMap<NaiveDate, Tally>,
    pub hours: [Tally; 24],
    /// Indexed by days from Sunday, like `DayOfWeek`.
    pub weekdays: [Tally; 7],
    pub first_day: Option<NaiveDate>,
    pub apps: Vec<StatsEntry>,
    pub destinations: Vec<StatsEntry>,
    pub file_types: Vec<StatsEntry>,
    pub today_tally: Tally,
    /// From exactly 7 days ago up to now, and the 7 days before that.
    pub past_7_days: usize,
    pub previous_7_days: usize,
    /// Days in a row with an item, up to today, or yesterday while today has none yet.
    pub streak: usize,
    pub longest_streak: usize,
    pub longest_streak_end: NaiveDate,
    pub busiest_day: Option<NaiveDate>,
    pub busiest_day_count: usize,
}

fn name_of(item: &HistoryItem) -> &str {
    if item.file_name.is_empty() { &item.file_path } else { &item.file_name }
}

fn last_extension(name: &str) -> &str {
    name.rfind('.').map(|p| &name[p + 1..]).unwrap_or("")
}

/// Images, recordings (videos, GIF screen recordings and sound) and other files.
pub fn kind_of(item: &HistoryItem) -> StatsKind {
    let name = name_of(item);
    let ext = last_extension(name).to_lowercase();
    const VIDEO: &[&str] = &[
        "mp4", "webm", "mkv", "avi", "vob", "ogv", "ogg", "mov", "qt", "wmv", "m4p", "m4v", "mpg", "mp2", "mpeg", "mpe", "mpv", "m2v", "flv", "f4v",
    ];
    const IMAGE: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "ico", "webp"];
    // A recording of the sound alone (`sharex_core::files::AUDIO_EXTENSIONS`).
    const AUDIO: &[&str] = &["mp3", "wav", "m4a", "aac", "opus", "flac", "wma"];
    if VIDEO.contains(&ext.as_str()) || AUDIO.contains(&ext.as_str()) || ext == "gif" {
        StatsKind::Recording
    } else if item.kind.eq_ignore_ascii_case("Image") || IMAGE.contains(&ext.as_str()) {
        StatsKind::Image
    } else {
        StatsKind::Other
    }
}

/// The upper-case extension, skipping what isn't really one (`GetFileType`).
fn file_type(item: &HistoryItem) -> Option<String> {
    let ext = last_extension(name_of(item));
    (!ext.is_empty() && ext.chars().count() <= 6 && ext.chars().all(char::is_alphanumeric)).then(|| ext.to_uppercase())
}

fn top_entries(counts: HashMap<String, (String, usize)>) -> Vec<StatsEntry> {
    let mut entries: Vec<StatsEntry> = counts.into_values().map(|(name, count)| StatsEntry { name, count }).collect();
    entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    if entries.len() > TOP_ENTRY_COUNT + 1 {
        let rest = entries[TOP_ENTRY_COUNT..].iter().map(|e| e.count).sum();
        entries.truncate(TOP_ENTRY_COUNT);
        entries.push(StatsEntry { name: String::new(), count: rest });
    }
    entries
}

fn increment(counts: &mut HashMap<String, (String, usize)>, name: Option<&str>) {
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        counts.entry(name.to_lowercase()).or_insert_with(|| (name.to_string(), 0)).1 += 1;
    }
}

impl HistoryStats {
    pub fn calculate(items: &[HistoryItem], now: NaiveDateTime, first_day_of_week: Weekday) -> Self {
        let mut stats = HistoryStats {
            today: now.date(),
            first_day_of_week,
            total: Tally::default(),
            daily: BTreeMap::new(),
            hours: [Tally::default(); 24],
            weekdays: [Tally::default(); 7],
            first_day: None,
            apps: Vec::new(),
            destinations: Vec::new(),
            file_types: Vec::new(),
            today_tally: Tally::default(),
            past_7_days: 0,
            previous_7_days: 0,
            streak: 0,
            longest_streak: 0,
            longest_streak_end: now.date(),
            busiest_day: None,
            busiest_day_count: 0,
        };
        let (mut apps, mut destinations, mut file_types) = (HashMap::new(), HashMap::new(), HashMap::new());
        let week_ago = now - Duration::days(7);
        let two_weeks_ago = now - Duration::days(14);
        for item in items {
            let Some(date) = item.date_time else { continue };
            let dt = date.with_timezone(&Local).naive_local();
            let kind = kind_of(item);
            stats.total.add(kind);
            stats.hours[dt.hour() as usize].add(kind);
            stats.weekdays[dt.weekday().num_days_from_sunday() as usize].add(kind);
            stats.daily.entry(dt.date()).or_default().add(kind);
            if dt <= now {
                if dt > week_ago {
                    stats.past_7_days += 1;
                } else if dt > two_weeks_ago {
                    stats.previous_7_days += 1;
                }
            }
            increment(&mut apps, item.process_name());
            increment(&mut destinations, Some(&item.host));
            increment(&mut file_types, file_type(item).as_deref());
        }
        stats.first_day = stats.daily.keys().next().copied();
        stats.apps = top_entries(apps);
        stats.destinations = top_entries(destinations);
        stats.file_types = top_entries(file_types);
        stats.calculate_highlights();
        stats
    }

    pub fn day(&self, day: NaiveDate) -> Tally {
        self.daily.get(&day).copied().unwrap_or_default()
    }

    pub fn days_counted(&self) -> usize {
        self.first_day.map(|f| (self.today - f).num_days().max(0) as usize + 1).unwrap_or(0)
    }

    pub fn count_days(&self, from: NaiveDate, to: NaiveDate, active: impl Fn(&Tally) -> bool) -> usize {
        // Every item can be dated after today: a range that ends before it starts is a panic.
        if from > to {
            return 0;
        }
        self.daily.range(from..=to).filter(|(_, t)| active(t)).count()
    }

    pub fn week_start(&self, day: NaiveDate) -> NaiveDate {
        let offset = (day.weekday().num_days_from_sunday() + 7 - self.first_day_of_week.num_days_from_sunday()) % 7;
        day - Duration::days(offset as i64)
    }

    /// The busiest hour for a filter.
    pub fn peak_hour(&self, filter: StatsFilter) -> Option<usize> {
        let mut peak = None;
        let mut max = 0;
        for (hour, tally) in self.hours.iter().enumerate() {
            if tally.get(filter) > max {
                max = tally.get(filter);
                peak = Some(hour);
            }
        }
        peak
    }

    fn calculate_highlights(&mut self) {
        self.today_tally = self.day(self.today);
        let mut day = if self.today_tally.total() > 0 { self.today } else { self.today - Duration::days(1) };
        while self.day(day).total() > 0 {
            self.streak += 1;
            day -= Duration::days(1);
        }
        let mut run = 0;
        let mut previous: Option<NaiveDate> = None;
        for (&day, tally) in &self.daily {
            let count = tally.total();
            if count == 0 {
                continue;
            }
            run = if run > 0 && previous.is_some_and(|p| p + Duration::days(1) == day) { run + 1 } else { 1 };
            previous = Some(day);
            if run > self.longest_streak {
                self.longest_streak = run;
                self.longest_streak_end = day;
            }
            if count > self.busiest_day_count {
                self.busiest_day_count = count;
                self.busiest_day = Some(day);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn item(name: &str, y: i32, m: u32, d: u32, h: u32) -> HistoryItem {
        let dt = Local.with_ymd_and_hms(y, m, d, h, 0, 0).single().unwrap();
        HistoryItem { file_name: name.into(), date_time: Some(dt.fixed_offset()), ..Default::default() }
    }

    #[test]
    fn a_history_that_is_all_in_the_future_has_no_days() {
        let now = NaiveDate::from_ymd_opt(2026, 11, 19).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let s = HistoryStats::calculate(&[item("a.png", 2026, 11, 20, 9)], now, Weekday::Mon);
        assert_eq!(s.count_days(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap(), s.today, |_| true), 0);
    }

    #[test]
    fn sound_is_a_recording() {
        for (name, kind) in [("a.m4a", StatsKind::Recording), ("a.MP3", StatsKind::Recording), ("a.ogg", StatsKind::Recording), ("a.txt", StatsKind::Other), ("a.png", StatsKind::Image)] {
            assert_eq!(kind_of(&item(name, 2026, 11, 18, 9)), kind, "{name}");
        }
    }

    #[test]
    fn calculate() {
        let items = vec![item("a.png", 2026, 11, 18, 9), item("b.mp4", 2026, 11, 19, 10), item("c.gif", 2026, 11, 19, 10), item("d.zip", 2026, 11, 10, 22)];
        let now = NaiveDate::from_ymd_opt(2026, 11, 19).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let s = HistoryStats::calculate(&items, now, Weekday::Mon);
        assert_eq!(s.total, Tally { images: 1, recordings: 2, other: 1 });
        assert_eq!(s.streak, 2);
        assert_eq!(s.today_tally.total(), 2);
        assert_eq!(s.past_7_days, 3);
        assert_eq!(s.previous_7_days, 1);
        assert_eq!(s.busiest_day_count, 2);
        assert_eq!(s.peak_hour(StatsFilter::All), Some(10));
        assert_eq!(s.week_start(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()), NaiveDate::from_ymd_opt(2026, 11, 16).unwrap());
        assert_eq!(s.file_types.len(), 4);
        assert_eq!(s.days_counted(), 10);
    }
}
