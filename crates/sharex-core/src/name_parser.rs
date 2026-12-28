//! File name patterns (`ShareX.HelpersLib.NameParser`): `%y-%mo`, `%ra{10}`, `%pn_%t`, ...

use chrono::{Datelike, Local, Offset, Timelike};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeStruct, Serializer};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameParserType {
    #[default]
    Default,
    /// Allows new lines (`%n`).
    Text,
    FileName,
    FilePath,
    /// URL path encodes.
    Url,
}

const NUMBERS: &str = "0123456789";
const ALPHANUMERIC: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const ALPHANUMERIC_INVERSE: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const HEXADECIMAL: &str = "0123456789ABCDEF";
const HEXADECIMAL_LOWER: &str = "0123456789abcdef";
const BASE56: &str = "23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz";

const ADJECTIVES: &str = include_str!("../assets/adjectives.txt");
const ANIMALS: &str = include_str!("../assets/animals.txt");
/// `Emoji.Emojis`, one per line: the smileys, animals and nature, food and drink, travel and places, and objects lists.
const EMOJI_LIST: &str = include_str!("../assets/emojis.txt");

/// The non-empty, trimmed lines of `text`.
fn non_empty_lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// The emojis, the adjectives and the animals, split once instead of on every `%remoji`, `%radjective` and `%ranimal`.
fn emojis() -> &'static [&'static str] {
    static LIST: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| non_empty_lines(EMOJI_LIST))
}

fn adjectives() -> &'static [&'static str] {
    static LIST: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| non_empty_lines(ADJECTIVES))
}

fn animals() -> &'static [&'static str] {
    static LIST: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| non_empty_lines(ANIMALS))
}

fn random_item<'a>(items: &[&'a str]) -> &'a str {
    if items.is_empty() { "" } else { items[fastrand::usize(..items.len())] }
}

fn random_line(text: &str) -> String {
    random_item(&non_empty_lines(text)).to_string()
}

/// A random character of an ASCII alphabet.
fn random_char(chars: &str) -> char {
    char::from(chars.as_bytes()[fastrand::usize(..chars.len())])
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn to_base(value: i64, radix: usize, digits: &str) -> String {
    let digits: Vec<char> = digits.chars().collect();
    let mut q = value.unsigned_abs() as usize;
    let mut out = Vec::new();
    while q > 0 {
        out.push(digits[q % radix]);
        q /= radix;
    }
    out.iter().rev().collect()
}

fn pad(s: String, digits: usize) -> String {
    if s.chars().count() >= digits {
        s
    } else {
        "0".repeat(digits - s.chars().count()) + &s
    }
}

/// `.NET` `GetWeekOfYear(date, CalendarWeekRule.FirstDay, DayOfWeek.Monday)`.
pub fn week_of_year(date: chrono::NaiveDate) -> u32 {
    let jan1 = chrono::NaiveDate::from_ymd_opt(date.year(), 1, 1).unwrap();
    let offset = jan1.weekday().num_days_from_monday();
    (date.ordinal0() + offset) / 7 + 1
}

/// `NameParser.CustomTimeZone` / `TaskSettingsUpload.CustomTimeZone`: a time zone as ShareX's settings store
/// it, which is .NET's `TimeZoneInfo` serialization. The id (`"Asia/Tokyo"`, written as a Windows id such as
/// `"W. Europe Standard Time"` by ShareX on Windows) names the zone for this port: it is resolved to an IANA
/// zone, Windows ids through the CLDR map, and an id neither knows uses the base offset ShareX stored with
/// it. `TimeZoneInfo.Utc` is the default.
///
/// An object that was read is written back unchanged, so ShareX's own files keep their exact value. A zone
/// this port resolves itself is written as the same seven-key object with `BaseUtcOffset` and
/// `AdjustmentRules` built from the resolved zone so .NET reproduces its daylight transitions.
#[derive(Clone, Debug, Eq)]
pub struct TimeZone {
    id: String,
    zone: Resolved,
    /// The object as it was read, written back unchanged when set, so a settings file keeps exactly what
    /// ShareX wrote for it, rule arrays included.
    raw: Option<serde_json::Value>,
}

impl PartialEq for TimeZone {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.zone == other.zone
    }
}

/// The zone the id resolved to: IANA when something knows it, otherwise the offset stored with the id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolved {
    Iana(chrono_tz::Tz),
    Fixed(chrono::FixedOffset),
}

impl TimeZone {
    /// `TimeZoneInfo.Utc`.
    pub fn utc() -> Self {
        Self {
            id: "UTC".into(),
            zone: Resolved::Iana(chrono_tz::Tz::UTC),
            raw: None,
        }
    }

    /// The id as ShareX stores it (`TimeZoneInfo.Id`).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The IANA zone name when this zone resolves to one (including Windows ids mapped via CLDR).
    pub fn iana_id(&self) -> Option<&'static str> {
        match self.zone {
            Resolved::Iana(tz) => Some(tz.name()),
            Resolved::Fixed(_) => None,
        }
    }

    /// `TimeZoneInfo.ConvertTime`: the wall time `now` is in this zone. The naming entries are wall-clock
    /// only, so the naive time carries them.
    pub fn convert(&self, now: chrono::DateTime<chrono::Local>) -> chrono::NaiveDateTime {
        match self.zone {
            Resolved::Iana(tz) => now.with_timezone(&tz).naive_local(),
            Resolved::Fixed(offset) => now.with_timezone(&offset).naive_local(),
        }
    }

    /// Resolves a `TimeZoneInfo.Id` on its own: an IANA id directly, a Windows id through the CLDR map, else
    /// UTC (the settings reader, which knows the stored offset, prefers that over UTC).
    pub fn parse(id: &str) -> Self {
        Self::resolve(id, None)
    }

    /// `TimeZoneInfo.GetSystemTimeZones` as `(id, display name)`: on Windows the system's zones by their Windows ids,
    /// sorted by base offset and then by display name ordinally, as .NET sorts them ("(UTC) Coordinated Universal Time"
    /// for `UTC` under an English UI language); elsewhere the IANA zones of `chrono_tz`, sorted by standard offset and
    /// then id.
    pub fn system_time_zones() -> Vec<(String, String)> {
        static ZONES: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        ZONES
            .get_or_init(|| {
                match crate::sys::system_time_zones().filter(|z| !z.is_empty()) {
                    Some(zones) => sorted_system_zones(zones),
                    None => Self::iana_time_zones(),
                }
            })
            .clone()
    }

    /// The IANA zones of `chrono_tz` as `(id, "(UTC+hh:mm) id")`, sorted by standard UTC offset and then id: the
    /// list where the system has none of its own.
    pub fn iana_time_zones() -> Vec<(String, String)> {
        static ZONES: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        ZONES
            .get_or_init(|| {
                let jan_ts = utc_midnight(2026, 1, 1);
                let jul_ts = utc_midnight(2026, 7, 1);
                let mut entries: Vec<(i32, &'static str)> = chrono_tz::TZ_VARIANTS
                    .iter()
                    .map(|tz| {
                        let offset =
                            utc_offset_secs(*tz, jan_ts).min(utc_offset_secs(*tz, jul_ts));
                        (offset, tz.name())
                    })
                    .collect();
                entries.sort_by(|(off_a, name_a), (off_b, name_b)| {
                    off_a.cmp(off_b).then_with(|| name_a.cmp(name_b))
                });
                entries
                    .into_iter()
                    .map(|(offset, name)| {
                        let sign = if offset < 0 { '-' } else { '+' };
                        let abs = offset.unsigned_abs();
                        let label =
                            format!("(UTC{sign}{:02}:{:02}) {name}", abs / 3600, (abs % 3600) / 60);
                        (name.to_string(), label)
                    })
                    .collect()
            })
            .clone()
    }

    /// Resolves the zone the way the settings carry it: the id when it is known, else the stored
    /// `BaseUtcOffset` as a fixed offset, else UTC.
    fn resolve(id: &str, base_utc_offset: Option<chrono::FixedOffset>) -> Self {
        let zone = id
            .parse::<chrono_tz::Tz>()
            .ok()
            .map(Resolved::Iana)
            .or_else(|| windows_zone(id).map(Resolved::Iana))
            .unwrap_or(Resolved::Fixed(
                base_utc_offset.unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap()),
            ));
        Self {
            id: id.to_string(),
            zone,
            raw: None,
        }
    }
}

impl Default for TimeZone {
    fn default() -> Self {
        Self::utc()
    }
}

/// .NET's order for `GetSystemTimeZones`: `BaseUtcOffset`, then `string.CompareOrdinal` of `DisplayName`.
fn sorted_system_zones(mut zones: Vec<crate::sys::SystemTimeZone>) -> Vec<(String, String)> {
    zones.sort_by(|a, b| a.base_utc_offset_minutes.cmp(&b.base_utc_offset_minutes).then_with(|| a.display_name.encode_utf16().cmp(b.display_name.encode_utf16())));
    zones.into_iter().map(|z| (z.id, z.display_name)).collect()
}

/// Windows time zone ids to their primary IANA zone (CLDR `windowsZones.xml`, territory 001), as .NET uses to
/// translate Windows ids.
const WINDOWS_ZONE_DATA: &str = include_str!("windows_time_zones.txt");

fn windows_zone(id: &str) -> Option<chrono_tz::Tz> {
    static PAIRS: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    PAIRS
        .get_or_init(|| {
            WINDOWS_ZONE_DATA
                .lines()
                .filter_map(|l| l.split_once(" = "))
                .collect()
        })
        .iter()
        .find(|(w, _)| *w == id)
        .and_then(|(_, iana)| iana.parse().ok())
}

/// Years scanned when building `.NET` `TimeZoneInfo.AdjustmentRule` entries from `chrono-tz`.
/// Starts at 2026 so zones that abolished DST earlier serialize cleanly with no rules, and runs
/// through 2099 (the full transition span embedded in `chrono-tz`).
const RULES_START_YEAR: i32 = 2026;
const RULES_END_YEAR: i32 = 2099;
/// Coarse probe step when scanning for offset transitions (3 days; the shortest gap between any
/// two IANA transitions in 2026..=2099 is ~7 days).
const PROBE_STEP_SECS: i64 = 3 * 86_400;

/// `.NET` `TimeZoneInfo.AdjustmentRule` serialized with ShareX's Newtonsoft settings
/// (`StringEnumConverter`, unspecified `DateTime` so `DateTimeZoneHandling.Local` on load does not
/// shift wall times by the host's local offset).
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct AdjustmentRule {
    date_start: String,
    date_end: String,
    daylight_delta: String,
    daylight_transition_start: TransitionTime,
    daylight_transition_end: TransitionTime,
    base_utc_offset_delta: String,
    no_daylight_transitions: bool,
}

/// `.NET` `TimeZoneInfo.TransitionTime`.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct TransitionTime {
    time_of_day: String,
    month: u32,
    week: u32,
    day: u32,
    day_of_week: &'static str,
    is_fixed_date_rule: bool,
}

#[derive(Clone, Copy, Debug)]
struct TzTransition {
    before: i32,
    after: i32,
    local_before: chrono::NaiveDateTime,
}

fn dotnet_day_of_week(w: chrono::Weekday) -> &'static str {
    match w {
        chrono::Weekday::Sun => "Sunday",
        chrono::Weekday::Mon => "Monday",
        chrono::Weekday::Tue => "Tuesday",
        chrono::Weekday::Wed => "Wednesday",
        chrono::Weekday::Thu => "Thursday",
        chrono::Weekday::Fri => "Friday",
        chrono::Weekday::Sat => "Saturday",
    }
}

fn format_date_midnight(d: chrono::NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}T00:00:00", d.year(), d.month(), d.day())
}

fn format_time_of_day(t: chrono::NaiveTime) -> String {
    format!(
        "0001-01-01T{:02}:{:02}:{:02}",
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn fixed_transition(dt: chrono::NaiveDateTime) -> TransitionTime {
    TransitionTime {
        time_of_day: format_time_of_day(dt.time()),
        month: dt.month(),
        week: 1,
        day: dt.day(),
        day_of_week: "Sunday",
        is_fixed_date_rule: true,
    }
}

fn fixed_transition_date(month: u32, day: u32) -> TransitionTime {
    TransitionTime {
        time_of_day: "0001-01-01T00:00:00".into(),
        month,
        week: 1,
        day,
        day_of_week: "Sunday",
        is_fixed_date_rule: true,
    }
}

fn floating_transition(
    month: u32,
    week: u32,
    day_of_week: chrono::Weekday,
    time: chrono::NaiveTime,
) -> TransitionTime {
    TransitionTime {
        time_of_day: format_time_of_day(time),
        month,
        week,
        day: 1,
        day_of_week: dotnet_day_of_week(day_of_week),
        is_fixed_date_rule: false,
    }
}

fn no_transition() -> TransitionTime {
    TransitionTime {
        time_of_day: "0001-01-01T00:00:00".into(),
        month: 0,
        week: 0,
        day: 0,
        day_of_week: "Sunday",
        is_fixed_date_rule: false,
    }
}

/// The timestamp of a day's start in UTC.
fn utc_midnight(year: i32, month: u32, day: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(year, month, day).expect("a real date").and_time(chrono::NaiveTime::MIN).and_utc().timestamp()
}

fn utc_offset_secs(tz: chrono_tz::Tz, utc_ts: i64) -> i32 {
    use chrono::TimeZone as _;
    let dt = chrono::DateTime::from_timestamp(utc_ts, 0)
        .expect("timestamp in range")
        .naive_utc();
    tz.offset_from_utc_datetime(&dt).fix().local_minus_utc()
}

/// Finds every UTC offset transition of `tz` whose pre-transition local wall date falls in
/// `RULES_START_YEAR..=RULES_END_YEAR`.
fn discover_transitions(tz: chrono_tz::Tz) -> Vec<TzTransition> {
    if tz == chrono_tz::Tz::UTC {
        return Vec::new();
    }
    let start_ts = utc_midnight(RULES_START_YEAR - 1, 12, 30);
    let end_ts = utc_midnight(RULES_END_YEAR + 1, 1, 3);

    let mut out = Vec::new();
    let mut t = start_ts;
    let mut off_t = utc_offset_secs(tz, t);
    while t < end_ts {
        let next_t = (t + PROBE_STEP_SECS).min(end_ts);
        let off_next = utc_offset_secs(tz, next_t);
        if off_next != off_t {
            let mut lo = t;
            let mut hi = next_t;
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if utc_offset_secs(tz, mid) == off_t {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let after = utc_offset_secs(tz, hi);
            let local_before = chrono::DateTime::from_timestamp(hi + off_t as i64, 0)
                .expect("timestamp in range")
                .naive_utc();
            if (RULES_START_YEAR..=RULES_END_YEAR).contains(&local_before.year()) {
                out.push(TzTransition {
                    before: off_t,
                    after,
                    local_before,
                });
            }
            t = hi;
            off_t = after;
        } else {
            t = next_t;
            off_t = off_next;
        }
    }
    out
}

/// Checks whether every transition datetime in `dts` fits a single fixed-date or floating-date
/// `.NET` `TransitionTime` rule.
fn fit_transition_pattern(dts: &[chrono::NaiveDateTime]) -> Option<TransitionTime> {
    let first = *dts.first()?;
    if dts
        .iter()
        .all(|d| d.month() == first.month() && d.day() == first.day() && d.time() == first.time())
    {
        return Some(fixed_transition(first));
    }
    if dts.iter().all(|d| {
        d.month() == first.month() && d.weekday() == first.weekday() && d.time() == first.time()
    }) {
        let is_last = |d: chrono::NaiveDate| (d + chrono::Duration::days(7)).month() != d.month();
        if dts.iter().all(|d| is_last(d.date())) {
            return Some(floating_transition(
                first.month(),
                5,
                first.weekday(),
                first.time(),
            ));
        }
        let nth = (first.day() - 1) / 7 + 1;
        if nth <= 4 && dts.iter().all(|d| (d.day() - 1) / 7 + 1 == nth) {
            return Some(floating_transition(
                first.month(),
                nth,
                first.weekday(),
                first.time(),
            ));
        }
    }
    None
}

/// Collapses all transitions in `RULES_START_YEAR..=RULES_END_YEAR` into a single repeating
/// `0001-01-01..9999-12-31` rule when every year follows the same two-transition pattern.
fn try_single_repeating_rule(
    by_year: &[Vec<TzTransition>],
    base_secs: i32,
) -> Option<AdjustmentRule> {
    let mut delta_secs = None;
    let mut starts = Vec::with_capacity(by_year.len());
    let mut ends = Vec::with_capacity(by_year.len());

    for trs in by_year {
        if trs.len() != 2 {
            return None;
        }
        let (start, end) = if trs[0].after > trs[0].before {
            (trs[0], trs[1])
        } else {
            (trs[1], trs[0])
        };
        if start.before != base_secs || end.after != base_secs || start.after != end.before {
            return None;
        }
        let delta = start.after - base_secs;
        if delta <= 0 {
            return None;
        }
        if let Some(expected) = delta_secs {
            if delta != expected {
                return None;
            }
        } else {
            delta_secs = Some(delta);
        }
        starts.push(start.local_before);
        ends.push(end.local_before);
    }

    let delta = delta_secs?;
    let start_pattern = fit_transition_pattern(&starts)?;
    let end_pattern = fit_transition_pattern(&ends)?;
    Some(AdjustmentRule {
        date_start: "0001-01-01T00:00:00".into(),
        date_end: "9999-12-31T00:00:00".into(),
        daylight_delta: format_time_span_secs(delta),
        daylight_transition_start: start_pattern,
        daylight_transition_end: end_pattern,
        base_utc_offset_delta: "00:00:00".into(),
        no_daylight_transitions: false,
    })
}

/// Builds per-year (and sub-year when a year has >2 transitions, e.g. Ramadan pauses) fixed-date
/// `.NET` adjustment rules covering `RULES_START_YEAR..=RULES_END_YEAR`.
fn build_per_year_rules(
    tz: chrono_tz::Tz,
    by_year: &[Vec<TzTransition>],
    base_secs: i32,
) -> Vec<AdjustmentRule> {
    let mut rules = Vec::new();
    for (idx, trs) in by_year.iter().enumerate() {
        let year = RULES_START_YEAR + idx as i32;
        let jan1 = chrono::NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
        let dec31 = chrono::NaiveDate::from_ymd_opt(year, 12, 31).unwrap();

        if trs.is_empty() {
            let mid_ts = utc_midnight(year, 7, 1);
            push_constant_rule(&mut rules, jan1, dec31, utc_offset_secs(tz, mid_ts), base_secs);
            continue;
        }

        let chunks: Vec<&[TzTransition]> = trs.chunks(2).collect();
        let mut seg_start = jan1;
        for (c_idx, chunk) in chunks.iter().enumerate() {
            let seg_end = if c_idx + 1 == chunks.len() {
                dec31
            } else {
                let last_d = chunk.last().unwrap().local_before.date();
                let next_d = chunks[c_idx + 1][0].local_before.date();
                let gap = (next_d - last_d).num_days();
                (last_d + chrono::Duration::days(gap / 2))
                    .min(next_d - chrono::Duration::days(1))
                    .max(last_d)
            };

            match *chunk {
                [t0, t1] => {
                    let (start, end) = if t0.after > t0.before {
                        (t0, t1)
                    } else {
                        (t1, t0)
                    };
                    let low = start.before.min(end.after);
                    let delta = start.after - low;
                    rules.push(AdjustmentRule {
                        date_start: format_date_midnight(seg_start),
                        date_end: format_date_midnight(seg_end),
                        daylight_delta: format_time_span_secs(delta),
                        daylight_transition_start: fixed_transition(start.local_before),
                        daylight_transition_end: fixed_transition(end.local_before),
                        base_utc_offset_delta: format_time_span_secs(low - base_secs),
                        no_daylight_transitions: false,
                    });
                }
                [t0] => {
                    push_single_transition_rules(
                        &mut rules, year, seg_start, seg_end, *t0, base_secs,
                    );
                }
                _ => unreachable!("chunks(2) yields 1 or 2 elements"),
            }

            if seg_end < dec31 {
                seg_start = seg_end + chrono::Duration::days(1);
            }
        }
    }
    rules
}

/// Emits the rule of a time without transitions, when its offset is not the zone's base.
fn push_constant_rule(
    rules: &mut Vec<AdjustmentRule>,
    date_start: chrono::NaiveDate,
    date_end: chrono::NaiveDate,
    offset_secs: i32,
    base_secs: i32,
) {
    if offset_secs == base_secs {
        return;
    }
    rules.push(AdjustmentRule {
        date_start: format_date_midnight(date_start),
        date_end: format_date_midnight(date_end),
        daylight_delta: "00:00:00".into(),
        daylight_transition_start: no_transition(),
        daylight_transition_end: no_transition(),
        base_utc_offset_delta: format_time_span_secs(offset_secs - base_secs),
        no_daylight_transitions: true,
    });
}

/// Emits 1 (or 2 if `[seg_start, seg_end]` spans the full calendar year) adjustment rule(s)
/// representing a single transition `t0` within `[seg_start, seg_end]`.
fn push_single_transition_rules(
    rules: &mut Vec<AdjustmentRule>,
    year: i32,
    seg_start: chrono::NaiveDate,
    seg_end: chrono::NaiveDate,
    t0: TzTransition,
    base_secs: i32,
) {
    let jan3 = chrono::NaiveDate::from_ymd_opt(year, 1, 3).unwrap();
    let dec29 = chrono::NaiveDate::from_ymd_opt(year, 12, 29).unwrap();

    // If the single transition spans nearly the whole calendar year (e.g. a future 1-transition
    // DST abolition year), split off a constant half-year so the dummy paired transition sits
    // strictly outside the active segment.
    if seg_start <= jan3 && seg_end >= dec29 {
        let mid = chrono::NaiveDate::from_ymd_opt(year, 6, 30).unwrap();
        if t0.local_before.date() <= mid {
            push_single_transition_rules(rules, year, seg_start, mid, t0, base_secs);
            push_constant_rule(
                rules,
                mid + chrono::Duration::days(1),
                seg_end,
                t0.after,
                base_secs,
            );
        } else {
            push_constant_rule(rules, seg_start, mid, t0.before, base_secs);
            push_single_transition_rules(
                rules,
                year,
                mid + chrono::Duration::days(1),
                seg_end,
                t0,
                base_secs,
            );
        }
        return;
    }

    let (low, delta) = if t0.after > t0.before {
        (t0.before, t0.after - t0.before)
    } else {
        (t0.after, t0.before - t0.after)
    };
    let (start_tr, end_tr) = if t0.after > t0.before {
        let dummy_end = if seg_end < dec29 {
            fixed_transition_date(12, 31)
        } else {
            fixed_transition_date(1, 2)
        };
        (fixed_transition(t0.local_before), dummy_end)
    } else {
        let dummy_start = if seg_start > jan3 {
            fixed_transition_date(1, 1)
        } else {
            fixed_transition_date(12, 30)
        };
        (dummy_start, fixed_transition(t0.local_before))
    };
    rules.push(AdjustmentRule {
        date_start: format_date_midnight(seg_start),
        date_end: format_date_midnight(seg_end),
        daylight_delta: format_time_span_secs(delta),
        daylight_transition_start: start_tr,
        daylight_transition_end: end_tr,
        base_utc_offset_delta: format_time_span_secs(low - base_secs),
        no_daylight_transitions: false,
    });
}

/// Computes `.NET`'s `BaseUtcOffset` and `AdjustmentRules` for a resolved zone.
fn zone_base_and_rules(zone: Resolved) -> (chrono::FixedOffset, Option<Vec<AdjustmentRule>>) {
    let tz = match zone {
        Resolved::Fixed(offset) => return (offset, None),
        Resolved::Iana(tz) => tz,
    };
    let transitions = discover_transitions(tz);
    if transitions.is_empty() {
        let mid_ts = utc_midnight(RULES_START_YEAR, 7, 1);
        let off = chrono::FixedOffset::east_opt(utc_offset_secs(tz, mid_ts))
            .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
        return (off, None);
    }

    let base_secs = transitions
        .iter()
        .flat_map(|t| [t.before, t.after])
        .min()
        .unwrap();
    let base = chrono::FixedOffset::east_opt(base_secs)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());

    let num_years = (RULES_END_YEAR - RULES_START_YEAR + 1) as usize;
    let mut by_year = vec![Vec::new(); num_years];
    for tr in transitions {
        let idx = (tr.local_before.year() - RULES_START_YEAR) as usize;
        by_year[idx].push(tr);
    }

    let rules = if let Some(single) = try_single_repeating_rule(&by_year, base_secs) {
        vec![single]
    } else {
        build_per_year_rules(tz, &by_year, base_secs)
    };
    (base, Some(rules))
}

/// `.NET TimeSpan.ToString()`: `09:00:00`, `-12:00:00`.
fn format_time_span_secs(total_secs: i32) -> String {
    let secs = total_secs.unsigned_abs();
    format!(
        "{}{:02}:{:02}:{:02}",
        if total_secs < 0 { "-" } else { "" },
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn format_time_span(offset: &chrono::FixedOffset) -> String {
    format_time_span_secs(offset.local_minus_utc())
}

/// The offsets .NET's `TimeSpan` spelling writes: `[-]hh:mm:ss[.fffffff]`.
fn parse_time_span(text: &str) -> Option<chrono::FixedOffset> {
    let (sign, rest) = text.strip_prefix('-').map_or((1i64, text), |t| (-1, t));
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let number = |text: &str| text.parse::<u32>().ok().map(i64::from);
    let (h, m, s) = (number(parts[0])?, number(parts[1])?, number(parts[2].split('.').next()?)?);
    chrono::FixedOffset::east_opt(i32::try_from(sign * (h * 3600 + m * 60 + s)).ok()?)

}

impl Serialize for TimeZone {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // What was read is what is written, so ShareX's own files keep their exact value.
        if let Some(raw) = &self.raw {
            return raw.serialize(serializer);
        }
        // Otherwise write the seven-key TimeZoneInfo shape .NET reads: .NET takes BaseUtcOffset and
        // AdjustmentRules from the serialized object as written and does not look the id up.
        let (base_offset, rules) = zone_base_and_rules(self.zone);
        let supports_dst = rules.is_some();
        let mut s = serializer.serialize_struct("TimeZone", 7)?;
        s.serialize_field("Id", &self.id)?;
        s.serialize_field("DisplayName", &Option::<&str>::None)?;
        s.serialize_field("StandardName", &Option::<&str>::None)?;
        s.serialize_field("DaylightName", &Option::<&str>::None)?;
        s.serialize_field("BaseUtcOffset", &format_time_span(&base_offset))?;
        s.serialize_field("AdjustmentRules", &rules)?;
        s.serialize_field("SupportsDaylightSavingTime", &supports_dst)?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for TimeZone {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TimeZoneVisitor;

        impl<'de> Visitor<'de> for TimeZoneVisitor {
            type Value = TimeZone;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a ShareX TimeZoneInfo object")
            }

            fn visit_str<E: de::Error>(self, id: &str) -> Result<Self::Value, E> {
                Ok(TimeZone::parse(id))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TimeZone::utc())
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(TimeZone::utc())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id = None;
                let mut base_utc_offset = None;
                let mut raw = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<serde_json::Value>()?;
                    match key.as_str() {
                        "Id" => id = value.as_str().map(str::to_string),
                        "BaseUtcOffset" => {
                            base_utc_offset = value.as_str().and_then(parse_time_span)
                        }
                        _ => {}
                    }
                    raw.insert(key, value);
                }
                let mut zone = TimeZone::resolve(id.as_deref().unwrap_or("UTC"), base_utc_offset);
                zone.raw = Some(serde_json::Value::Object(raw));
                Ok(zone)
            }
        }

        deserializer.deserialize_any(TimeZoneVisitor)
    }
}

/// Characters not allowed in file names (`Path.GetInvalidFileNameChars` on Windows).
fn invalid_file_name_char(c: char) -> bool {
    (c as u32) < 32 || matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/')
}

/// `FileHelpers.SanitizeFileName`.
pub fn sanitize_file_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !invalid_file_name_char(*c))
        .collect()
}

/// How long a file or folder may be called: a name has 255 bytes on Linux and macOS, and 255 UTF-16 units on Windows.
/// The rest is for what comes after it: an extension, ` (2)`, `-thumbnail`.
const MAX_NAME_SIZE: usize = 230;

/// `name`, cut to what a file can be called with its extension kept. The settings' limit counts characters, of which a
/// Chinese or Japanese one takes three bytes: 100 of them are too long a name on Linux.
pub fn shorten_file_name(name: &str) -> String {
    shorten_name(name, if cfg!(windows) { char::len_utf16 } else { char::len_utf8 })
}

fn shorten_name(name: &str, size: fn(char) -> usize) -> String {
    let size_of = |text: &str| text.chars().map(size).sum::<usize>();
    if size_of(name) <= MAX_NAME_SIZE {
        return name.to_string();
    }
    let extension = name.rfind('.').map_or("", |at| &name[at..]);
    let extension = if size_of(extension) <= 20 { extension } else { "" };
    let mut left = MAX_NAME_SIZE - size_of(extension);
    let kept = name[..name.len() - extension.len()].chars().take_while(|&c| {
        let fits = size(c) <= left;
        left = left.saturating_sub(size(c));
        fits
    });
    kept.chain(extension.chars()).collect()
}

/// `FileHelpers.SanitizePath`: keeps the root and separators.
pub fn sanitize_path(path: &str) -> String {
    // `FileHelpers.GetPathRoot`: everything up to the first `:\`.
    let root_len = match path.find(":\\") {
        Some(i) if i > 0 => i + 2,
        _ => 0,
    };
    let (root, rest) = path.split_at(root_len);
    let rest: String = rest
        .trim()
        .chars()
        .filter(|c| matches!(c, '\\' | '/') || !invalid_file_name_char(*c))
        .collect();
    if cfg!(windows) { format!("{root}{}", without_trailing_dots(&rest)) } else { format!("{root}{rest}") }
}

/// The path without the points and spaces at the end of its folders' names. Windows leaves them out of the folder it
/// makes, but not when a file in it is opened: nothing can be saved in the folder of a window called `Loading...`.
fn without_trailing_dots(path: &str) -> String {
    path.split_inclusive(['\\', '/'])
        .map(|part| {
            let name = part.trim_end_matches(['\\', '/']);
            let kept = if matches!(name, "." | "..") { name } else { name.trim_end_matches(['.', ' ']) };
            format!("{kept}{}", &part[name.len()..])
        })
        .collect()
}

/// `HttpUtility.UrlPathEncode`: encodes spaces and non-ASCII characters.
fn url_path_encode(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c == ' ' {
            out.push_str("%20");
        } else if c.is_ascii() && !c.is_ascii_control() {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02x}"));
            }
        }
    }
    out
}

/// Stands for a `%` of a window's title or a process name while the entries of the pattern are replaced. A
/// noncharacter, which no text has.
const LITERAL_PERCENT: char = '\u{FDD0}';

/// `text` of another program, kept from being read as entries: a window called `50%discount` is not named with the day,
/// and a web page can't have a file read into the name with a title of `%rf{...}`. C# replaces the entries in it.
fn literal(text: &str) -> String {
    text.replace('%', &LITERAL_PERCENT.to_string())
}

/// Replaces every `from` with a newly generated value each time.
fn replace_all(s: &str, from: &str, mut f: impl FnMut() -> String) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(from) {
        out.push_str(&rest[..i]);
        out.push_str(&f());
        rest = &rest[i + from.len()..];
    }
    out.push_str(rest);
    out
}

/// `%entry{a,b}` occurrences: the full text and the arguments.
fn entries_with_args(text: &str, entry: &str) -> Vec<(String, Vec<String>)> {
    let open = format!("{entry}{{");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(end) = after.find('}') else { break };
        let args = &after[..end];
        out.push((
            format!("{open}{args}}}"),
            args.split(',').map(|a| a.to_string()).collect(),
        ));
        rest = &after[end + 1..];
    }
    out
}

/// Every value is a count, a width or a radix, so it is kept to `0..=MAX_VALUE`: `%i{-1}` made a width of
/// `usize::MAX` and panicked, and a huge count allocated gigabytes while the pattern preview parsed it.
fn entries_with_values(text: &str, entry: &str) -> Vec<(String, Vec<i64>)> {
    const MAX_VALUE: i64 = 4096;
    entries_with_args(text, entry)
        .into_iter()
        .map(|(t, a)| (t, a.iter().map(|v| v.trim().parse::<i64>().unwrap_or(0).clamp(0, MAX_VALUE)).collect()))
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct NameParser {
    pub kind: NameParserType,
    pub max_name_length: usize,
    pub max_title_length: usize,
    /// `%i` and the other auto increment entries; incremented when a pattern uses it.
    pub auto_increment_number: i64,
    pub image_width: u32,
    pub image_height: u32,
    pub window_text: Option<String>,
    pub process_name: Option<String>,
    /// The date and time entries name this zone instead of local time when set (`NameParser.CustomTimeZone`).
    pub custom_time_zone: Option<TimeZone>,
    /// `%rf` reads files: only for trusted patterns.
    pub allow_file_read: bool,
    /// The name is only shown in the settings: a `%rf` file that can't be read is a message in it
    /// (`NameParser.IsPreviewMode`).
    pub preview: bool,
}

impl NameParser {
    pub fn new(kind: NameParserType) -> Self {
        Self {
            kind,
            allow_file_read: true,
            ..Self::default()
        }
    }

    pub fn parse_with(kind: NameParserType, pattern: &str) -> String {
        Self::new(kind).parse(pattern)
    }

    fn sanitize_input(&self, input: &str) -> String {
        let s = input.trim().replace(' ', "_");
        if matches!(
            self.kind,
            NameParserType::FileName | NameParserType::FilePath
        ) {
            sanitize_file_name(&s)
        } else {
            s
        }
    }

    pub fn parse(&mut self, pattern: &str) -> String {
        self.parse_at(pattern, Local::now())
    }

    /// `Parse` at a given instant, so the naming entries can be tested at a pinned time instead of the clock.
    pub fn parse_at(&mut self, pattern: &str, instant: chrono::DateTime<chrono::Local>) -> String {
        if pattern.is_empty() {
            return String::new();
        }
        let mut s = pattern.to_string();
        if let Some(t) = &self.window_text {
            let mut t = self.sanitize_input(t);
            if self.max_title_length > 0 {
                t = t.chars().take(self.max_title_length).collect();
            }
            s = s.replace("%t", &literal(&t));
        }
        if let Some(p) = &self.process_name {
            s = s.replace("%pn", &literal(&self.sanitize_input(p)));
        }
        let width = if self.image_width > 0 {
            self.image_width.to_string()
        } else {
            String::new()
        };
        let height = if self.image_height > 0 {
            self.image_height.to_string()
        } else {
            String::new()
        };
        s = s.replace("%width", &width).replace("%height", &height);

        // `NameParser.Parse`: DateTime.Now, converted to CustomTimeZone when one is set
        // (`TimeZoneInfo.ConvertTime`). The entries are wall-clock only, so the naive time carries them.
        let now = match self.custom_time_zone.as_ref() {
            Some(tz) => tz.convert(instant),
            None => instant.naive_local(),
        };
        // `%mon2` and `%w2` are the English names, `%mon` and `%w` the names in the user's language.
        let month_en = now.format("%B").to_string();
        let day_en = now.format("%A").to_string();
        s = s
            .replace("%mon2", &month_en)
            .replace("%mon", &crate::locale::month_name(now.month(), false))
            .replace("%yy", &now.format("%y").to_string())
            .replace("%y", &now.year().to_string())
            .replace("%mo", &pad(now.month().to_string(), 2))
            .replace("%d", &pad(now.day().to_string(), 2));
        let hour = if s.contains("%pm") {
            match now.hour() {
                0 => "12".to_string(),
                h if h > 12 => pad((h - 12).to_string(), 2),
                h => pad(h.to_string(), 2),
            }
        } else {
            pad(now.hour().to_string(), 2)
        };
        s = s
            .replace("%h", &hour)
            .replace("%mi", &pad(now.minute().to_string(), 2))
            .replace("%s", &pad(now.second().to_string(), 2))
            .replace(
                "%ms",
                &pad((now.and_utc().timestamp_subsec_millis()).to_string(), 3),
            )
            .replace("%wy", &week_of_year(now.date()).to_string())
            .replace("%w2", &day_en)
            .replace("%w", &crate::locale::day_name(now.weekday(), false))
            .replace("%pm", if now.hour() >= 12 { "PM" } else { "AM" });
        // `%unix` is the UTC instant itself (`DateTimeOffset.UtcNow`), whatever zone the entries use.
        s = s.replace(
            "%unix",
            &instant.with_timezone(&chrono::Utc).timestamp().to_string(),
        );

        // Every auto increment entry starts with `%i`.
        if s.contains("%i") {
            // `AutoIncrementNumber++` wraps as C#'s unchecked arithmetic does; a number edited to the maximum in the
            // settings file must not panic a debug build.
            self.auto_increment_number = self.auto_increment_number.wrapping_add(1);
            let n = self.auto_increment_number;
            for (entry, digits) in [("%ib", ALPHANUMERIC_INVERSE), ("%iB", ALPHANUMERIC)] {
                for (t, v) in entries_with_values(&s, entry) {
                    let radix = v[0] as usize;
                    if (2..=digits.len()).contains(&radix) {
                        s = s.replace(&t, &pad(to_base(n, radix, digits), v.get(1).map_or(0, |&w| w as usize)));
                    }
                }
            }
            // The number, at least this many digits wide: `%i{4}`, or 0 for `%i`.
            let numbers: [(&str, &dyn Fn(usize) -> String); 7] = [
                ("%iAa", &|width| pad(to_base(n, 62, ALPHANUMERIC), width)),
                ("%iaA", &|width| pad(to_base(n, 62, ALPHANUMERIC_INVERSE), width)),
                ("%ia", &|width| pad(to_base(n, 36, ALPHANUMERIC), width).to_lowercase()),
                ("%iA", &|width| pad(to_base(n, 36, ALPHANUMERIC), width)),
                ("%ix", &|width| format!("{n:0width$x}")),
                ("%iX", &|width| format!("{n:0width$X}")),
                ("%i", &|width| format!("{n:0width$}")),
            ];
            for (entry, number) in numbers {
                for (t, v) in entries_with_values(&s, entry) {
                    s = s.replace(&t, &number(v[0] as usize));
                }
                s = s.replace(entry, &number(0));
            }
        }

        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_default();
        let domain = std::env::var("USERDOMAIN").unwrap_or_else(|_| hostname());
        s = s
            .replace("%uln", &domain)
            .replace("%un", &user)
            .replace("%cn", &hostname());
        if self.kind == NameParserType::Text {
            s = s.replace("%n", if cfg!(windows) { "\r\n" } else { "\n" });
        }

        s = replace_all(&s, "%radjective", || title_case(random_item(adjectives())));
        s = replace_all(&s, "%ranimal", || title_case(random_item(animals())));
        for (t, args) in entries_with_args(&s, "%rf") {
            if !self.allow_file_read {
                s = s.replace(&t, "");
                continue;
            }
            let path = std::path::PathBuf::from(args.first().cloned().unwrap_or_default());
            let text = if crate::files::is_text_file(&path) { crate::files::read_text(&path).ok() } else { None };
            // Each occurrence gets a line of its own (`ReplaceAll` with `GetRandomLineFromFile`).
            s = replace_all(&s, &t, || match &text {
                Some(text) => random_line(text),
                None if self.preview => sharex_l10n::tr(sharex_l10n::helpers::NameParser_Valid_text_file_required).to_string(),
                None => String::new(),
            });
        }
        let repeats: [(&str, &dyn Fn() -> String); 6] = [
            ("%rna", &|| random_char(BASE56).to_string()),
            ("%rn", &|| random_char(NUMBERS).to_string()),
            ("%ra", &|| random_char(ALPHANUMERIC).to_string()),
            ("%rx", &|| random_char(HEXADECIMAL_LOWER).to_string()),
            ("%rX", &|| random_char(HEXADECIMAL).to_string()),
            ("%remoji", &|| random_item(emojis()).to_string()),
        ];
        for (entry, generate) in repeats {
            for (t, v) in entries_with_values(&s, entry) {
                s = replace_all(&s, &t, || (0..v[0]).map(|_| generate()).collect());
            }
        }
        for (entry, generate) in repeats {
            s = replace_all(&s, entry, generate);
        }
        s = replace_all(&s, "%guid", || {
            uuid::Uuid::new_v4().to_string().to_lowercase()
        });
        s = replace_all(&s, "%GUID", || {
            uuid::Uuid::new_v4().to_string().to_uppercase()
        });

        s = s.replace(LITERAL_PERCENT, "%");
        s = match self.kind {
            NameParserType::FileName => sanitize_file_name(&s),
            NameParserType::FilePath => sanitize_path(&s),
            NameParserType::Url => url_path_encode(&s),
            _ => s,
        };
        if self.max_name_length > 0 {
            s = s.chars().take(self.max_name_length).collect();
        }
        match self.kind {
            NameParserType::FileName => shorten_file_name(&s),
            // Each folder's name: `\\` is a part of a name but on Windows.
            NameParserType::FilePath => s.split_inclusive(std::path::is_separator).map(|part| {
                let name = part.trim_end_matches(std::path::is_separator);
                shorten_file_name(name) + &part[name.len()..]
            }).collect(),
            _ => s,
        }
    }
}

/// `Environment.MachineName`: a GUI-launched process on Linux or macOS usually has no `HOSTNAME` variable, so the
/// system is asked.
fn hostname() -> String {
    crate::sys::machine_name()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    /// A window's title is another program's text (a web page chooses its own), so nothing in it is an entry.
    #[test]
    fn a_window_title_is_not_read_as_entries() {
        let file = sharex_test_support::temp_dir("name-parser").join("secret.txt");
        std::fs::write(&file, "secret").unwrap();
        let mut p = NameParser::new(NameParserType::Text);
        p.window_text = Some(format!("50%discount %rf{{{}}} %i", file.display()));
        p.process_name = Some("a%yb".into());
        let name = p.parse("%pn %t %i");
        // The title's spaces become underscores, also those of a temp folder that has some.
        assert_eq!(name, format!("a%yb 50%discount_%rf{{{}}}_%i 1", file.display().to_string().replace(' ', "_")));
        p.kind = NameParserType::Url;
        p.window_text = Some("50%d".into());
        assert_eq!(p.parse("%t"), "50%d");
    }

    #[test]
    fn names_are_no_longer_than_a_file_can_be_called() {
        let bytes = |name: &str| shorten_name(name, char::len_utf8);
        assert_eq!(bytes("\u{753b}\u{9762}.png"), "\u{753b}\u{9762}.png");
        // 76 characters of three bytes, the last that fits, and the extension.
        let long = bytes(&("\u{753b}".repeat(100) + ".png"));
        assert_eq!((long.len(), long.chars().count(), long.ends_with(".png")), (229, 79, true));
        assert_eq!(shorten_name(&"a".repeat(300), char::len_utf16).len(), MAX_NAME_SIZE);
        // A point in a sentence begins no extension.
        assert_eq!(bytes(&("a. ".to_string() + &"b".repeat(300))).len(), MAX_NAME_SIZE);
        let mut p = NameParser::new(NameParserType::FilePath);
        p.window_text = Some("\u{753b}".repeat(300));
        let path = p.parse("%y/%t/x");
        assert!(path.ends_with("/x"));
        assert!(path.split('/').all(|name| name.chars().map(if cfg!(windows) { char::len_utf16 } else { char::len_utf8 }).sum::<usize>() <= MAX_NAME_SIZE));
    }

    #[test]
    fn an_offset_is_read_within_a_day() {
        let seconds = |text| parse_time_span(text).map(|o| o.local_minus_utc());
        assert_eq!(seconds("05:30:00"), Some(19800));
        assert_eq!(seconds("-08:00:00.0000000"), Some(-28800));
        for bad in ["9999999999999999:00:00", "25:00:00", "--1:00:00", "1:00"] {
            assert_eq!(seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn system_zones_sort_by_offset_then_display_name() {
        let z = |id: &str, name: &str, offset: i32| crate::sys::SystemTimeZone { id: id.into(), display_name: name.into(), base_utc_offset_minutes: offset };
        let sorted = sorted_system_zones(vec![
            z("Tokyo Standard Time", "(UTC+09:00) Osaka, Sapporo, Tokyo", 540),
            z("UTC", "(UTC) Coordinated Universal Time", 0),
            z("GMT Standard Time", "(UTC+00:00) Dublin, Edinburgh, Lisbon, London", 0),
            z("Dateline Standard Time", "(UTC-12:00) International Date Line West", -720),
        ]);
        let ids: Vec<&str> = sorted.iter().map(|(id, _)| id.as_str()).collect();
        // Ordinally ')' (41) comes before '+' (43), so "(UTC)" comes before "(UTC+00:00)".
        assert_eq!(ids, ["Dateline Standard Time", "UTC", "GMT Standard Time", "Tokyo Standard Time"]);
        // Windows lists its own zones, UTC among them as "(UTC) <name>". The name follows the machine's UI language
        // (the Windows tests in `sys` check the English one), so only its form is checked here.
        if cfg!(windows) {
            let zones = TimeZone::system_time_zones();
            let utc = zones.iter().find(|(id, _)| id == "UTC").expect("Windows lists UTC");
            assert!(utc.1.starts_with("(UTC) "), "{}", utc.1);
        }
        // A Windows id still resolves for the file names.
        assert_eq!(TimeZone::parse("Tokyo Standard Time").iana_id(), Some("Asia/Tokyo"));
    }
    #[test]
    fn date_and_random() {
        let now = Local::now();
        assert_eq!(
            NameParser::parse_with(NameParserType::FilePath, "%y-%mo"),
            format!("{}-{:02}", now.year(), now.month())
        );
        let r = NameParser::parse_with(NameParserType::FileName, "%ra{10}");
        assert_eq!(r.len(), 10);
        assert!(r.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(!NameParser::parse_with(NameParserType::FileName, "%ranimal").is_empty());
        assert!(!NameParser::parse_with(NameParserType::FileName, "%remoji").is_empty());
    }

    #[test]
    fn month_and_day_names_in_english_and_in_the_users_language() {
        let at = Local.with_ymd_and_hms(2026, 3, 4, 12, 0, 0).unwrap();
        let mut p = NameParser::new(NameParserType::Text);
        assert_eq!(p.parse_at("%mon2 %w2", at), "March Wednesday");
        let local = format!("{} {}", crate::locale::month_name(3, false), crate::locale::day_name(chrono::Weekday::Wed, false));
        assert_eq!(p.parse_at("%mon %w", at), local);
    }

    #[test]
    fn auto_increment() {
        let mut p = NameParser::new(NameParserType::FileName);
        p.auto_increment_number = 9;
        assert_eq!(p.parse("img_%i{3}_%ix"), "img_010_a");
        assert_eq!(p.auto_increment_number, 10);
        // The largest number wraps rather than overflowing.
        p.auto_increment_number = i64::MAX;
        assert_eq!(p.parse("%i"), i64::MIN.to_string());
    }

    #[test]
    fn negative_and_huge_counts_are_clamped_instead_of_panicking() {
        let mut p = NameParser::new(NameParserType::FileName);
        p.auto_increment_number = 9;
        assert_eq!(p.parse("%i{-1}"), "10");
        assert_eq!(p.parse("%iAa{-1}_%ib{16,-1}_%ix{-5}"), "B_b_b");
        assert_eq!(p.parse("%rn{2000000000}").len(), MAX_NAME_SIZE);
        p.kind = NameParserType::Text;
        assert_eq!(p.parse("%rn{2000000000}").len(), 4096);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_a_message_in_a_preview() {
        let message = sharex_l10n::tr(sharex_l10n::helpers::NameParser_Valid_text_file_required);
        let mut p = NameParser::new(NameParserType::Text);
        assert_eq!(p.parse("a%rf{missing.txt}"), "a");
        p.preview = true;
        assert_eq!(p.parse("a%rf{missing.txt}"), format!("a{message}"));
        assert_eq!(p.parse("a%rf{image.png}"), format!("a{message}"));
    }

    #[test]
    fn folder_names_do_not_end_in_points_on_windows() {
        let cut = without_trailing_dots;
        assert_eq!(cut("2026-12\\Loading..."), "2026-12\\Loading");
        assert_eq!(cut("Loading... \\a.b/c. ."), "Loading\\a.b/c");
        assert_eq!(cut(".\\..\\a"), ".\\..\\a");
        assert_eq!(cut("\\\\server\\share\\"), "\\\\server\\share\\");
        let mut p = NameParser::new(NameParserType::FilePath);
        p.window_text = Some("Loading...".into());
        let folder = crate::test_support::temp_dir("points").join(p.parse("%t"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.png"), b"x").unwrap();
    }

    #[test]
    fn window_text_sanitized() {
        let mut p = NameParser::new(NameParserType::FileName);
        p.window_text = Some("My: Window".into());
        p.process_name = Some("app".into());
        assert_eq!(p.parse("%pn_%t"), "app_My_Window");
    }

    #[test]
    fn weeks() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(); // Jan 1 2026 is a Thursday.
        assert_eq!(week_of_year(d), 2);
    }

    #[test]
    fn time_zone_resolves_ids() {
        // 2026-07-15T12:00:00Z: the instants below are pinned, so these hold on any machine's local zone.
        let summer = chrono::Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap();
        assert_eq!(TimeZone::default().id(), "UTC");
        assert_eq!(
            TimeZone::default()
                .convert(summer.with_timezone(&Local))
                .to_string(),
            "2026-07-15 12:00:00"
        );
        assert_eq!(
            TimeZone::parse("Asia/Tokyo")
                .convert(summer.with_timezone(&Local))
                .to_string(),
            "2026-07-15 21:00:00"
        );
        assert_eq!(
            TimeZone::parse("UTC")
                .convert(summer.with_timezone(&Local))
                .to_string(),
            "2026-07-15 12:00:00"
        );
        // Settings written by ShareX on Windows keep a Windows id, which the CLDR map resolves.
        let berlin = TimeZone::parse("W. Europe Standard Time");
        assert_eq!(berlin.id(), "W. Europe Standard Time");
        assert_eq!(
            berlin.convert(summer.with_timezone(&Local)).to_string(),
            "2026-07-15 14:00:00"
        ); // CEST.
        // An id nothing knows on its own falls back to UTC, keeping its text.
        let unknown = TimeZone::parse("Mars/Phobos");
        assert_eq!(unknown.id(), "Mars/Phobos");
        assert_eq!(
            unknown.convert(summer.with_timezone(&Local)).to_string(),
            "2026-07-15 12:00:00"
        );
    }

    #[test]
    fn every_vendored_windows_zone_resolves() {
        for line in WINDOWS_ZONE_DATA.lines() {
            let Some((_, iana)) = line.split_once(" = ") else {
                continue;
            };
            assert!(
                iana.parse::<chrono_tz::Tz>().is_ok(),
                "{iana} is not a zone chrono-tz knows"
            );
        }
    }

    #[test]
    fn time_zone_reads_sharex_json() {
        // A minimal TimeZoneInfo object, the shape this port writes: .NET reads the offset from it as
        // written, so what was read is written back unchanged.
        let json = r#"{"Id":"Asia/Tokyo","DisplayName":null,"StandardName":null,"DaylightName":null,
            "BaseUtcOffset":"09:00:00","AdjustmentRules":null,"SupportsDaylightSavingTime":false}"#;
        let tz: TimeZone = serde_json::from_str(json).unwrap();
        let summer = chrono::Utc
            .with_ymd_and_hms(2026, 7, 15, 12, 0, 0)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(tz.id(), "Asia/Tokyo");
        assert_eq!(tz.convert(summer).to_string(), "2026-07-15 21:00:00");
        assert_eq!(
            serde_json::to_value(&tz).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );

        // Rule arrays .NET writes survive the round-trip too, not just the id.
        let written = r#"{"Id":"Europe/Amsterdam","DisplayName":"(UTC+01:00) Amsterdam","StandardName":"W. Europe Standard Time",
            "DaylightName":"W. Europe Summer Time","BaseUtcOffset":"01:00:00","AdjustmentRules":[{"DateStart":"0001-01-01T00:00:00",
            "DateEnd":"9999-12-31T23:59:59.9999999Z","DaylightDelta":"01:00:00","DaylightTransitionStart":{"TimeOfDay":"0001-01-01T02:00:00",
            "Month":3,"Week":5,"Day":1,"DayOfWeek":"Sunday","IsFixedDateRule":false},"DaylightTransitionEnd":{"TimeOfDay":"0001-01-01T03:00:00",
            "Month":10,"Week":5,"Day":1,"DayOfWeek":"Sunday","IsFixedDateRule":false},"BaseUtcOffsetDelta":"00:00:00","NoDaylightTransitions":false}],
            "SupportsDaylightSavingTime":true}"#;
        let amsterdam: TimeZone = serde_json::from_str(written).unwrap();
        assert_eq!(amsterdam.convert(summer).to_string(), "2026-07-15 14:00:00"); // CEST, rules and all.
        assert_eq!(
            serde_json::to_value(&amsterdam).unwrap(),
            serde_json::from_str::<serde_json::Value>(written).unwrap()
        );

        // An id neither chrono-tz nor the CLDR map knows keeps the offset ShareX stored with it, as the C#
        // app would use it, instead of UTC.
        let fixed = r#"{"Id":"Future/CustomZone","DisplayName":null,"StandardName":null,"DaylightName":null,
            "BaseUtcOffset":"05:30:00","AdjustmentRules":null,"SupportsDaylightSavingTime":false}"#;
        let fixed: TimeZone = serde_json::from_str(fixed).unwrap();
        assert_eq!(fixed.convert(summer).to_string(), "2026-07-15 17:30:00");
        let west = r#"{"Id":"Old/Zone","BaseUtcOffset":"-07:00:00","DisplayName":null}"#;
        let west: TimeZone = serde_json::from_str(west).unwrap();
        assert_eq!(west.convert(summer).to_string(), "2026-07-15 05:00:00");

        // A settings file can also carry a Windows id, null, or a bare id.
        let win: TimeZone =
            serde_json::from_str(r#"{"Id":"W. Europe Standard Time","DisplayName":null}"#).unwrap();
        assert_eq!(win.convert(summer).to_string(), "2026-07-15 14:00:00");
        assert_eq!(
            serde_json::from_str::<TimeZone>("null").unwrap(),
            TimeZone::utc()
        );
        assert_eq!(
            serde_json::from_str::<TimeZone>(r#""Asia/Tokyo""#)
                .unwrap()
                .id(),
            "Asia/Tokyo"
        );
        assert_eq!(
            serde_json::from_str::<TimeZone>("{}").unwrap(),
            TimeZone::utc()
        );

        // A zone this port writes itself has the same seven-key shape, UTC by default.
        assert_eq!(
            serde_json::to_value(TimeZone::default()).unwrap(),
            serde_json::json!({
                "Id": "UTC", "DisplayName": null, "StandardName": null, "DaylightName": null,
                "BaseUtcOffset": "00:00:00", "AdjustmentRules": null, "SupportsDaylightSavingTime": false
            })
        );
        // Tokyo has no daylight time, so writing it without AdjustmentRules is exact for the C# app.
        assert_eq!(
            serde_json::to_value(TimeZone::parse("Asia/Tokyo")).unwrap(),
            serde_json::json!({
                "Id": "Asia/Tokyo", "DisplayName": null, "StandardName": null, "DaylightName": null,
                "BaseUtcOffset": "09:00:00", "AdjustmentRules": null, "SupportsDaylightSavingTime": false
            })
        );
        // Berlin has daylight time, so it writes the repeating EU floating AdjustmentRule.
        let berlin = serde_json::to_value(TimeZone::parse("Europe/Berlin")).unwrap();
        assert_eq!(
            berlin,
            serde_json::json!({
                "Id": "Europe/Berlin",
                "DisplayName": null,
                "StandardName": null,
                "DaylightName": null,
                "BaseUtcOffset": "01:00:00",
                "AdjustmentRules": [{
                    "DateStart": "0001-01-01T00:00:00",
                    "DateEnd": "9999-12-31T00:00:00",
                    "DaylightDelta": "01:00:00",
                    "DaylightTransitionStart": {
                        "TimeOfDay": "0001-01-01T02:00:00",
                        "Month": 3, "Week": 5, "Day": 1, "DayOfWeek": "Sunday",
                        "IsFixedDateRule": false
                    },
                    "DaylightTransitionEnd": {
                        "TimeOfDay": "0001-01-01T03:00:00",
                        "Month": 10, "Week": 5, "Day": 1, "DayOfWeek": "Sunday",
                        "IsFixedDateRule": false
                    },
                    "BaseUtcOffsetDelta": "00:00:00",
                    "NoDaylightTransitions": false
                }],
                "SupportsDaylightSavingTime": true
            })
        );

        // BaseUtcOffset is the standard offset, with the .NET TimeSpan spelling.
        let offset = |id: &str| {
            serde_json::to_value(TimeZone::parse(id)).unwrap()["BaseUtcOffset"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(offset("Pacific/Chatham"), "12:45:00");
        assert_eq!(offset("Australia/Sydney"), "10:00:00"); // Standard, not the daylight 11:00.
        assert_eq!(offset("Etc/GMT+12"), "-12:00:00"); // POSIX sign: Etc/GMT+12 is UTC-12.

        // A written zone reads back identically (both fixed and DST zones).
        for id in [
            "Asia/Tokyo",
            "Europe/Berlin",
            "Australia/Sydney",
            "Africa/Casablanca",
        ] {
            let tz = TimeZone::parse(id);
            let json = serde_json::to_string(&tz).unwrap();
            let back: TimeZone = serde_json::from_str(&json).unwrap();
            assert_eq!(back, tz, "round-trip failed for {id}");
        }
    }

    #[test]
    fn time_zone_adjustment_rules_cover_all_zone_shapes() {
        // Northern hemisphere (US): 2nd Sunday of March 02:00 -> 1st Sunday of November 02:00.
        let ny = serde_json::to_value(TimeZone::parse("America/New_York")).unwrap();
        assert_eq!(ny["BaseUtcOffset"], "-05:00:00");
        assert_eq!(ny["SupportsDaylightSavingTime"], true);
        let ny_rules = ny["AdjustmentRules"].as_array().unwrap();
        assert_eq!(ny_rules.len(), 1);
        assert_eq!(ny_rules[0]["DaylightDelta"], "01:00:00");
        assert_eq!(ny_rules[0]["DaylightTransitionStart"]["Month"], 3);
        assert_eq!(ny_rules[0]["DaylightTransitionStart"]["Week"], 2);
        assert_eq!(
            ny_rules[0]["DaylightTransitionStart"]["IsFixedDateRule"],
            false
        );
        assert_eq!(ny_rules[0]["DaylightTransitionEnd"]["Month"], 11);
        assert_eq!(ny_rules[0]["DaylightTransitionEnd"]["Week"], 1);

        // Southern hemisphere + half-hour DST delta: Australia/Lord_Howe (+10:30, +00:30 DST).
        let lh = serde_json::to_value(TimeZone::parse("Australia/Lord_Howe")).unwrap();
        assert_eq!(lh["BaseUtcOffset"], "10:30:00");
        assert_eq!(lh["SupportsDaylightSavingTime"], true);
        let lh_rules = lh["AdjustmentRules"].as_array().unwrap();
        assert_eq!(lh_rules.len(), 1);
        assert_eq!(lh_rules[0]["DaylightDelta"], "00:30:00");
        assert_eq!(lh_rules[0]["DaylightTransitionStart"]["Month"], 10);
        assert_eq!(lh_rules[0]["DaylightTransitionEnd"]["Month"], 4);

        // 2-hour DST delta: Antarctica/Troll (00:00 base, +02:00 DST).
        let troll = serde_json::to_value(TimeZone::parse("Antarctica/Troll")).unwrap();
        assert_eq!(troll["BaseUtcOffset"], "00:00:00");
        assert_eq!(troll["AdjustmentRules"][0]["DaylightDelta"], "02:00:00");

        // Negative-DST IANA zone normalized to positive DaylightDelta: Europe/Dublin.
        let dublin = serde_json::to_value(TimeZone::parse("Europe/Dublin")).unwrap();
        assert_eq!(dublin["BaseUtcOffset"], "00:00:00");
        assert_eq!(dublin["SupportsDaylightSavingTime"], true);
        assert_eq!(dublin["AdjustmentRules"].as_array().unwrap().len(), 1);
        assert_eq!(dublin["AdjustmentRules"][0]["DaylightDelta"], "01:00:00");
        assert_eq!(
            dublin["AdjustmentRules"][0]["DaylightTransitionStart"]["Month"],
            3
        );
        assert_eq!(
            dublin["AdjustmentRules"][0]["DaylightTransitionEnd"]["Month"],
            10
        );

        // Windows id resolved through CLDR gets full rules too while keeping its Windows id.
        let win = serde_json::to_value(TimeZone::parse("W. Europe Standard Time")).unwrap();
        assert_eq!(win["Id"], "W. Europe Standard Time");
        assert_eq!(win["BaseUtcOffset"], "01:00:00");
        assert_eq!(win["SupportsDaylightSavingTime"], true);
        assert_eq!(win["AdjustmentRules"].as_array().unwrap().len(), 1);

        // Irregular per-year zone (Israel: Friday before last Sunday of March) emits non-overlapping
        // fixed-date rules covering 2026..=2099.
        let jerusalem = serde_json::to_value(TimeZone::parse("Asia/Jerusalem")).unwrap();
        assert_eq!(jerusalem["BaseUtcOffset"], "02:00:00");
        assert_eq!(jerusalem["SupportsDaylightSavingTime"], true);
        let j_rules = jerusalem["AdjustmentRules"].as_array().unwrap();
        assert_eq!(
            j_rules.len(),
            (RULES_END_YEAR - RULES_START_YEAR + 1) as usize
        );
        assert_eq!(j_rules[0]["DateStart"], "2026-01-01T00:00:00");
        assert_eq!(j_rules[0]["DateEnd"], "2026-12-31T00:00:00");
        assert_eq!(
            j_rules[0]["DaylightTransitionStart"]["IsFixedDateRule"],
            true
        );
        assert_eq!(j_rules[0]["DaylightTransitionStart"]["Month"], 3);
        assert_eq!(j_rules[0]["DaylightTransitionStart"]["Day"], 27);

        // Ramadan pause zone with 3-transition years (Africa/Casablanca): every rule pair has
        // strictly non-overlapping [DateStart, DateEnd] dates.
        let casa = serde_json::to_value(TimeZone::parse("Africa/Casablanca")).unwrap();
        assert_eq!(casa["BaseUtcOffset"], "00:00:00");
        assert_eq!(casa["SupportsDaylightSavingTime"], true);
        let c_rules = casa["AdjustmentRules"].as_array().unwrap();
        assert!(c_rules.len() > (RULES_END_YEAR - RULES_START_YEAR + 1) as usize);
        for pair in c_rules.windows(2) {
            let prev_end = pair[0]["DateEnd"].as_str().unwrap();
            let next_start = pair[1]["DateStart"].as_str().unwrap();
            assert!(
                prev_end < next_start,
                "overlapping rules: {prev_end} vs {next_start}"
            );
        }

        // Every IANA zone in chrono-tz serializes cleanly with non-overlapping rules and valid
        // SupportsDaylightSavingTime flag.
        for tz in chrono_tz::TZ_VARIANTS {
            let v = serde_json::to_value(TimeZone::parse(tz.name())).unwrap();
            let supports = v["SupportsDaylightSavingTime"].as_bool().unwrap();
            match &v["AdjustmentRules"] {
                serde_json::Value::Null => assert!(!supports, "{}", tz.name()),
                serde_json::Value::Array(rules) => {
                    assert!(supports && !rules.is_empty(), "{}", tz.name());
                    for pair in rules.windows(2) {
                        assert!(
                            pair[0]["DateEnd"].as_str().unwrap()
                                < pair[1]["DateStart"].as_str().unwrap(),
                            "overlapping rules in {}",
                            tz.name()
                        );
                    }
                }
                other => panic!("unexpected AdjustmentRules for {}: {other}", tz.name()),
            }
        }
    }

    #[test]
    fn custom_time_zone_used_for_dates() {
        // Pinned instants: noon UTC in summer and in winter, and the wall times below are hand-derived, so
        // they hold whatever the machine's local zone is.
        let summer = chrono::Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap();
        let winter = chrono::Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
        let name_at = |zone: &str, pattern: &str, instant: chrono::DateTime<chrono::Utc>| {
            let mut p = NameParser::new(NameParserType::FileName);
            p.custom_time_zone = Some(TimeZone::parse(zone));
            p.parse_at(pattern, instant.with_timezone(&Local))
        };

        // Europe/Berlin: CEST (+02) in July, CET (+01) in January.
        assert_eq!(
            name_at("Europe/Berlin", "%y-%mo-%d_%h-%mi", summer),
            "2026-07-15_14-00"
        );
        assert_eq!(
            name_at("Europe/Berlin", "%y-%mo-%d_%h-%mi", winter),
            "2026-01-15_13-00"
        );
        // America/New_York: EDT (-04) in July, EST (-05) in January.
        assert_eq!(
            name_at("America/New_York", "%y-%mo-%d_%h-%mi", summer),
            "2026-07-15_08-00"
        );
        assert_eq!(
            name_at("America/New_York", "%y-%mo-%d_%h-%mi", winter),
            "2026-01-15_07-00"
        );
        // Asia/Tokyo has no daylight time: +09 all year.
        assert_eq!(
            name_at("Asia/Tokyo", "%y-%mo-%d_%h-%mi", summer),
            "2026-07-15_21-00"
        );
        assert_eq!(
            name_at("Asia/Tokyo", "%y-%mo-%d_%h-%mi", winter),
            "2026-01-15_21-00"
        );
        // Pacific/Kiritimati (+14) is on the next day already.
        assert_eq!(
            name_at("Pacific/Kiritimati", "%y-%mo-%d_%h-%mi", summer),
            "2026-07-16_02-00"
        );

        // `%unix` is the UTC instant itself, not the zoned wall time.
        assert_eq!(
            name_at("Asia/Tokyo", "%unix", summer),
            summer.timestamp().to_string()
        );
        assert_eq!(
            name_at("America/New_York", "%unix", winter),
            winter.timestamp().to_string()
        );
    }

    #[test]
    fn dates_stay_local_without_a_custom_zone() {
        let summer = chrono::Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap();
        let now = summer.with_timezone(&Local);
        let mut p = NameParser::new(NameParserType::FileName);
        assert_eq!(
            p.parse_at("%y-%mo-%d_%h-%mi", now),
            format!(
                "{}-{:02}-{:02}_{:02}-{:02}",
                now.year(),
                now.month(),
                now.day(),
                now.hour(),
                now.minute()
            )
        );
        assert_eq!(p.parse_at("%unix", now), summer.timestamp().to_string());
    }

    #[test]
    fn system_time_zones_lists_and_resolves() {
        let zones = TimeZone::iana_time_zones();
        assert_eq!(zones.len(), chrono_tz::TZ_VARIANTS.len());
        assert!(zones.contains(&("UTC".into(), "(UTC+00:00) UTC".into())));
        assert!(zones.contains(&("Asia/Tokyo".into(), "(UTC+09:00) Asia/Tokyo".into())));
        assert!(zones.contains(&("America/New_York".into(), "(UTC-05:00) America/New_York".into())));
        assert!(zones.contains(&(
            "Pacific/Chatham".into(),
            "(UTC+12:45) Pacific/Chatham".into()
        )));

        let tokyo = TimeZone::parse("Asia/Tokyo");
        assert_eq!(tokyo.id(), "Asia/Tokyo");
        assert_eq!(tokyo.iana_id(), Some("Asia/Tokyo"));

        let win = TimeZone::parse("W. Europe Standard Time");
        assert_eq!(win.id(), "W. Europe Standard Time");
        assert_eq!(win.iana_id(), Some("Europe/Berlin"));

        let unknown = TimeZone::parse("Mars/Phobos");
        assert_eq!(unknown.id(), "Mars/Phobos");
        assert_eq!(unknown.iana_id(), None);
    }
}
