//! Numbers, dates and times in the user's regional format, as .NET formats them with the current culture, which
//! ShareX never sets and so is the system's: `{0:g}` (short date and time), `{0:G}` (short date and long time),
//! `{0:t}`, `N0`, `0.0` and `0.#`.
//!
//! The system's formats come from [`crate::sys`]: `GetLocaleInfoEx` on Windows, the POSIX locale of the environment
//! on Linux and macOS (#310, #371). Where the system has none, or the locale is POSIX's `C`, the invariant formats
//! below are used: ISO dates, 24-hour times, English names, a decimal point and comma grouping.

use crate::sys::{self, LocaleItem};
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

/// The short date and the time without seconds (`g`).
pub fn short_date_time(dt: &NaiveDateTime) -> String {
    format!("{} {}", short_date(&dt.date()), time(&dt.time(), false))
}

/// The short date and the time with seconds (`G`).
pub fn date_time(dt: &NaiveDateTime) -> String {
    format!("{} {}", short_date(&dt.date()), time(&dt.time(), true))
}

/// The time without seconds (`t`).
pub fn short_time(dt: &NaiveDateTime) -> String {
    time(&dt.time(), false)
}

/// The short date (`d`).
fn short_date(date: &NaiveDate) -> String {
    sys::format_date(date, None, None)
        .or_else(|| sys::locale_info(LocaleItem::ShortDatePattern).map(|p| Dates::REGION.format_picture(date, &p)))
        .unwrap_or_else(|| date.format("%Y-%m-%d").to_string())
}

/// The long time (`T`), or the short time (`t`) without `seconds`: the long time pattern without its seconds, as
/// Windows' `TIME_NOSECONDS` makes it.
fn time(time: &NaiveTime, seconds: bool) -> String {
    sys::format_time(time, seconds)
        .or_else(|| {
            sys::locale_info(LocaleItem::LongTimePattern)
                .map(|p| format_time_picture(time, &if seconds { p } else { without_seconds(&p) }))
        })
        .unwrap_or_else(|| time.format(if seconds { "%H:%M:%S" } else { "%H:%M" }).to_string())
}

const ENGLISH_DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const ENGLISH_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The first day of the week of the user's region (`DateTimeFormat.FirstDayOfWeek`), Monday when the system does
/// not say.
pub fn first_day_of_week() -> chrono::Weekday {
    sys::first_day_of_week().unwrap_or(chrono::Weekday::Mon)
}

/// The name of a day of the week, abbreviated or full.
pub fn day_name(day: chrono::Weekday, abbreviated: bool) -> String {
    Dates::REGION.day_name(day, abbreviated)
}

/// The name of a month (1 to 12), abbreviated or full.
pub fn month_name(month: u32, abbreviated: bool) -> String {
    Dates::REGION.month_name(month, abbreviated)
}

/// The language and the formats dates are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dates(Option<&'static str>);

impl Dates {
    /// Those of the user's region (`CultureInfo.CurrentCulture`).
    pub const REGION: Self = Self(None);

    /// Those for dates and day names in ShareX's own texts (`StatsFormat.DateCulture`): of the language ShareX is shown
    /// in, or of the user's region when it speaks that language too.
    pub fn in_shown_language() -> Self {
        Self::of(sharex_l10n::language(), sys::region_language().as_deref())
    }

    fn of(shown: &'static str, region: Option<&str>) -> Self {
        if region.is_some_and(|region| primary(region).eq_ignore_ascii_case(primary(shown))) { Self::REGION } else { Self(Some(shown)) }
    }

    fn is_english(self) -> bool {
        self.0.is_some_and(|language| primary(language) == "en")
    }

    fn info(self, item: LocaleItem) -> Option<String> {
        let Some(language) = self.0 else { return sys::locale_info(item) };
        // A language the system doesn't have (on Linux) leaves the region's, except for English, which is below.
        sys::language_info(language, item).or_else(|| if self.is_english() { None } else { sys::locale_info(item) })
    }

    /// The name of a day of the week, abbreviated or full.
    pub fn day_name(self, day: chrono::Weekday, abbreviated: bool) -> String {
        let i = day.num_days_from_monday() as u8;
        let item = if abbreviated { LocaleItem::AbbreviatedDayName(i) } else { LocaleItem::DayName(i) };
        self.info(item).unwrap_or_else(|| english_name(ENGLISH_DAYS[i as usize], abbreviated))
    }

    /// The name of a month (1 to 12), abbreviated or full.
    pub fn month_name(self, month: u32, abbreviated: bool) -> String {
        let i = (month.clamp(1, 12) - 1) as u8;
        let item = if abbreviated { LocaleItem::AbbreviatedMonthName(i) } else { LocaleItem::MonthName(i) };
        self.info(item).unwrap_or_else(|| english_name(ENGLISH_MONTHS[i as usize], abbreviated))
    }

    /// The long date pattern (`LongDatePattern`), in .NET/Win32 picture syntax. POSIX locales have none, so there it
    /// follows the short date's order: month first (`dddd, MMMM d, yyyy`) or day first.
    pub fn long_date_pattern(self) -> String {
        self.info(LocaleItem::LongDatePattern).unwrap_or_else(|| {
            let month_first = self.info(LocaleItem::ShortDatePattern).map_or(self.is_english(), |p| {
                let fields = parse_picture(&p, DATE_FIELDS);
                fields.iter().find_map(|f| match f {
                    Part::Field(c @ ('d' | 'M' | 'y'), _) => Some(*c),
                    _ => None,
                }) == Some('M')
            });
            if month_first { "dddd, MMMM d, yyyy" } else { "dddd, d MMMM yyyy" }.into()
        })
    }

    /// Formats a date with a Win32 date picture (`d`, `dd`, `ddd`, `dddd`, `M` .. `MMMM`, `y` .. `yyyy`, quoted text).
    pub fn format(self, date: &NaiveDate, pattern: &str) -> String {
        sys::format_date(date, Some(pattern), self.0).unwrap_or_else(|| self.format_picture(date, pattern))
    }
}

/// The language of a culture's name: `es` of `es-MX`.
fn primary(culture: &str) -> &str {
    culture.split(['-', '_']).next().unwrap_or_default()
}

fn english_name(name: &str, abbreviated: bool) -> String {
    if abbreviated { name[..3].to_string() } else { name.to_string() }
}

/// The short date pattern of the user's region (`ShortDatePattern`), in .NET/Win32 picture syntax. Without one it
/// is the ISO order the short dates above fall back to.
pub fn short_date_pattern() -> String {
    sys::locale_info(LocaleItem::ShortDatePattern).unwrap_or_else(|| "yyyy-MM-dd".into())
}

// --- Pictures (.NET/Win32 custom date and time formats) ---

/// The letters of a date picture (`GetDateFormatEx`): day, month, year and era.
pub(crate) const DATE_FIELDS: &[char] = &['d', 'M', 'y', 'g'];
/// The letters of a time picture (`GetTimeFormatEx`): 12- and 24-hour hours, minutes, seconds and the AM/PM mark.
pub(crate) const TIME_FIELDS: &[char] = &['h', 'H', 'm', 's', 't'];

/// A piece of a picture: a run of one field letter, or literal text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Field(char, usize),
    Text(String),
}

/// Appends literal text to `parts`, joining it to the text before it.
pub(crate) fn push_text(parts: &mut Vec<Part>, text: &str) {
    if text.is_empty() {
        return;
    }
    match parts.last_mut() {
        Some(Part::Text(t)) => t.push_str(text),
        _ => parts.push(Part::Text(text.to_string())),
    }
}

/// Splits a picture into runs of the `fields` letters and literal text. Text in single quotes is literal, and two
/// single quotes in it are one.
pub(crate) fn parse_picture(pattern: &str, fields: &[char]) -> Vec<Part> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            let mut text = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        text.push('\'');
                        i += 2;
                        continue;
                    }
                    break;
                }
                text.push(chars[i]);
                i += 1;
            }
            push_text(&mut parts, &text);
            i += 1;
        } else if fields.contains(&c) {
            let mut n = 1;
            while chars.get(i + n) == Some(&c) {
                n += 1;
            }
            parts.push(Part::Field(c, n));
            i += n;
        } else {
            push_text(&mut parts, c.encode_utf8(&mut [0; 4]));
            i += 1;
        }
    }
    parts
}

/// Writes parts back as a picture, quoting text that has letters or a single quote in it and keeping spaces outside
/// the quotes (`d 'de' MMMM`, `H 'h' mm 'min'`).
pub(crate) fn render_picture(parts: &[Part]) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            Part::Field(c, n) => out.extend(std::iter::repeat_n(*c, *n)),
            Part::Text(t) if t.chars().any(|c| c.is_ascii_alphabetic() || c == '\'') => {
                let trimmed = t.trim_matches(' ');
                let lead = t.len() - t.trim_start_matches(' ').len();
                let trail = t.len() - t.trim_end_matches(' ').len();
                out.extend(std::iter::repeat_n(' ', lead));
                out.push('\'');
                out.push_str(&trimmed.replace('\'', "''"));
                out.push('\'');
                out.extend(std::iter::repeat_n(' ', trail));
            }
            Part::Text(t) => out.push_str(t),
        }
    }
    out
}

/// A time picture without its seconds, as Windows' `TIME_NOSECONDS` does: the seconds go with the separator in front
/// of them (`h:mm:ss tt` is `h:mm tt`), or with the text after them when that is a word (`H時mm分ss秒` is
/// `H時mm分`).
pub(crate) fn without_seconds(pattern: &str) -> String {
    let mut parts = parse_picture(pattern, TIME_FIELDS);
    let Some(i) = parts.iter().position(|p| matches!(p, Part::Field('s', _))) else {
        return pattern.to_string();
    };
    let separator_before =
        i >= 2 && matches!(&parts[i - 1], Part::Text(t) if !t.chars().any(char::is_alphanumeric));
    if separator_before {
        parts.drain(i - 1..=i);
    } else if matches!(parts.get(i + 1), Some(Part::Text(_))) {
        parts.drain(i..=i + 1);
    } else {
        parts.remove(i);
    }
    if let Some(Part::Text(t)) = parts.first_mut() {
        *t = t.trim_start().to_string();
        if t.is_empty() {
            parts.remove(0);
        }
    }
    if let Some(Part::Text(t)) = parts.last_mut() {
        *t = t.trim_end().to_string();
        if t.is_empty() {
            parts.pop();
        }
    }
    render_picture(&parts)
}

impl Dates {
    /// Formats a date with a picture, by the names in [`LocaleItem`] rather than by the system.
    fn format_picture(self, date: &NaiveDate, pattern: &str) -> String {
        let mut out = String::new();
        for part in parse_picture(pattern, DATE_FIELDS) {
            match part {
                Part::Field('d', n) => out.push_str(&match n {
                    1 => date.day().to_string(),
                    2 => format!("{:02}", date.day()),
                    3 => self.day_name(date.weekday(), true),
                    _ => self.day_name(date.weekday(), false),
                }),
                Part::Field('M', n) => out.push_str(&match n {
                    1 => date.month().to_string(),
                    2 => format!("{:02}", date.month()),
                    3 => self.month_name(date.month(), true),
                    _ => self.month_name(date.month(), false),
                }),
                Part::Field('y', n) => out.push_str(&match n {
                    1 => (date.year() % 100).to_string(),
                    2 => format!("{:02}", date.year() % 100),
                    n => format!("{:0w$}", date.year(), w = n.min(4)),
                }),
                // The era (`g`) is left out, as Gregorian dates show none.
                Part::Field(..) => {}
                Part::Text(t) => out.push_str(&t),
            }
        }
        out
    }
}

fn format_time_picture(time: &NaiveTime, pattern: &str) -> String {
    let pm = time.hour() >= 12;
    let designator = || {
        let item = if pm { LocaleItem::PmDesignator } else { LocaleItem::AmDesignator };
        sys::locale_info(item).unwrap_or_else(|| if pm { "PM" } else { "AM" }.into())
    };
    let number = |v: u32, n: usize| if n == 1 { v.to_string() } else { format!("{v:02}") };
    let mut out = String::new();
    for part in parse_picture(pattern, TIME_FIELDS) {
        match part {
            Part::Field('h', n) => out.push_str(&number(match time.hour() % 12 { 0 => 12, h => h }, n)),
            Part::Field('H', n) => out.push_str(&number(time.hour(), n)),
            Part::Field('m', n) => out.push_str(&number(time.minute(), n)),
            Part::Field('s', n) => out.push_str(&number(time.second().min(59), n)),
            Part::Field('t', 1) => out.extend(designator().chars().next()),
            Part::Field('t', _) => out.push_str(&designator()),
            Part::Field(..) => {}
            Part::Text(t) => out.push_str(&t),
        }
    }
    out
}

// --- Numbers ---

/// The region's decimal separator (`NumberDecimalSeparator`), `.` when the system has none.
pub fn decimal_separator() -> String {
    sys::locale_info(LocaleItem::DecimalSeparator).unwrap_or_else(|| ".".into())
}

/// The region's digit group separator (`NumberGroupSeparator`). When the system has none it is a comma, or a
/// no-break space where the decimal separator is already a comma.
pub fn group_separator() -> String {
    sys::locale_info(LocaleItem::GroupSeparator)
        .unwrap_or_else(|| if decimal_separator() == "," { "\u{a0}" } else { "," }.into())
}

/// A number with the region's digit grouping (`N0`).
pub fn number(n: i64) -> String {
    group_digits(n, &group_separator())
}

fn group_digits(n: i64, separator: &str) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push_str(separator);
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// A number with `places` decimals and the region's decimal separator, rounded half away from zero like .NET's
/// `0` and `0.0` formats.
pub fn decimal(value: f64, places: u32) -> String {
    decimal_with(value, places, &decimal_separator())
}

/// A number with at most `places` decimals and the region's decimal separator, like .NET's `0.#` and `0.##`
/// formats: trailing zeros after the separator are left out, and the separator with them.
pub fn decimal_up_to(value: f64, places: u32) -> String {
    let separator = decimal_separator();
    trim_decimals(decimal_with(value, places, &separator), &separator)
}

fn decimal_with(value: f64, places: u32, separator: &str) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let places = places.min(99) as usize;
    let negative = value.is_sign_negative() && value != 0.0;
    // .NET formats a `double` by taking 15 significant digits first and then rounding halves away from zero, so
    // binary values just below a decimal half (such as 1.45, 0.35 or 0.285) round up as their decimal text reads.
    let scientific = format!("{:.14e}", value.abs());
    let (mantissa, exp) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exp: i64 = exp.parse().unwrap_or(0);
    let sig: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    // `sig[0]` is at `10^exp`, so `exp + 1` digits sit before the separator and `places` after it.
    let keep = exp + 1 + places as i64;
    let digit_at = |i: i64| -> u8 {
        if i < 0 { 0 } else { sig.get(i as usize).copied().unwrap_or(b'0') - b'0' }
    };
    let round_up = keep >= 0 && digit_at(keep) >= 5;
    let mut digits: Vec<u8> = (0..keep.max(0) as usize).map(|i| b'0' + digit_at(i as i64)).collect();
    if round_up {
        let mut carry = true;
        for d in digits.iter_mut().rev() {
            if *d == b'9' {
                *d = b'0';
            } else {
                *d += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    while digits.len() <= places {
        digits.insert(0, b'0');
    }
    let split = digits.len() - places;
    let non_zero = digits.iter().any(|&d| d != b'0');
    let mut out = String::with_capacity(digits.len() + separator.len() + 1);
    if negative && non_zero {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&digits[..split]).unwrap_or("0"));
    if places > 0 {
        out.push_str(separator);
        out.push_str(std::str::from_utf8(&digits[split..]).unwrap_or(""));
    }
    out
}

fn trim_decimals(text: String, separator: &str) -> String {
    match text.rfind(separator) {
        Some(at) if !separator.is_empty() => {
            let trimmed = text[at + separator.len()..].trim_end_matches('0');
            if trimmed.is_empty() { text[..at].to_string() } else { format!("{}{separator}{trimmed}", &text[..at]) }
        }
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_decimals_half_away_from_zero() {
        let separator = decimal_separator();
        assert_eq!(decimal(2.5, 0), "3");
        assert_eq!(decimal(12.4, 0), "12");
        assert_eq!(decimal(0.25, 1), format!("0{separator}3"));
        assert_eq!(decimal(100.0, 1), format!("100{separator}0"));
        assert_eq!(decimal(66.666, 1), format!("66{separator}7"));
    }

    #[test]
    fn decimals_take_the_given_separator() {
        assert_eq!(decimal_with(50.55, 1, ","), "50,6");
        assert_eq!(decimal_with(1.45, 1, ","), "1,5");
        assert_eq!(decimal_with(0.35, 1, "."), "0.4");
        assert_eq!(decimal_with(0.285, 2, ","), "0,29");
        assert_eq!(decimal_with(0.049999999999999996, 1, "."), "0.1");
        assert_eq!(decimal_with(99.95, 1, ","), "100,0");
        assert_eq!(decimal_with(1.3, 2, ","), "1,30");
        assert_eq!(decimal_with(1.3, 2, "."), "1.30");
        assert_eq!(decimal_with(1234.5, 1, "٫"), "1234٫5");
        assert_eq!(decimal_with(-2.25, 1, ","), "-2,3");
        assert_eq!(decimal_with(-2.5, 0, ","), "-3");
        assert_eq!(decimal_with(-0.001, 1, ","), "0,0");
        assert_eq!(decimal_with(7.0, 0, ","), "7");
    }

    #[test]
    fn up_to_decimals_drop_trailing_zeros() {
        assert_eq!(trim_decimals(decimal_with(0.5, 1, ","), ","), "0,5");
        assert_eq!(trim_decimals(decimal_with(2.0, 1, ","), ","), "2");
        assert_eq!(trim_decimals(decimal_with(1.25, 2, "."), "."), "1.25");
        assert_eq!(trim_decimals(decimal_with(1.20, 2, "."), "."), "1.2");
        assert_eq!(trim_decimals(decimal_with(10.0, 2, "."), "."), "10");
        assert_eq!(trim_decimals(decimal_with(-0.75, 1, ","), ","), "-0,8");
        assert_eq!(trim_decimals(decimal_with(100.0, 0, "."), "."), "100");
        let separator = decimal_separator();
        assert_eq!(decimal_up_to(1.5, 1), format!("1{separator}5"));
        assert_eq!(decimal_up_to(3.0, 2), "3");
    }

    #[test]
    fn groups_digits_in_threes_with_the_sign_in_front() {
        assert_eq!(group_digits(0, ","), "0");
        assert_eq!(group_digits(999, ","), "999");
        assert_eq!(group_digits(1000, ","), "1,000");
        assert_eq!(group_digits(1234567, "."), "1.234.567");
        assert_eq!(group_digits(-1234567, "\u{202f}"), "-1\u{202f}234\u{202f}567");
        assert_eq!(group_digits(i64::MIN, ","), "-9,223,372,036,854,775,808");
        assert_eq!(number(1234), format!("1{}234", group_separator()));
    }

    #[test]
    fn pictures_split_into_fields_and_text() {
        use Part::*;
        assert_eq!(
            parse_picture("dd.MM.yyyy", DATE_FIELDS),
            vec![Field('d', 2), Text(".".into()), Field('M', 2), Text(".".into()), Field('y', 4)]
        );
        assert_eq!(
            parse_picture("d 'de' MMMM 'de' yyyy", DATE_FIELDS),
            vec![Field('d', 1), Text(" de ".into()), Field('M', 4), Text(" de ".into()), Field('y', 4)]
        );
        assert_eq!(parse_picture("'o''clock'", DATE_FIELDS), vec![Text("o'clock".into())]);
        // Time letters are text in a date picture, and date letters in a time picture.
        assert_eq!(parse_picture("hh", DATE_FIELDS), vec![Text("hh".into())]);
        assert_eq!(parse_picture("d", TIME_FIELDS), vec![Text("d".into())]);
    }

    #[test]
    fn pictures_render_back_with_letters_quoted() {
        for pattern in ["dd/MM/yyyy", "yyyy'年'MM'月'dd'日'", "d 'de' MMMM 'de' yyyy", "'o''clock' h"] {
            let fields = if pattern.contains('h') { TIME_FIELDS } else { DATE_FIELDS };
            let parts = parse_picture(pattern, fields);
            assert_eq!(parse_picture(&render_picture(&parts), fields), parts, "{pattern}");
        }
        assert_eq!(render_picture(&[Part::Field('y', 4), Part::Text("年".into())]), "yyyy年");
        assert_eq!(render_picture(&[Part::Text("at".into())]), "'at'");
        assert_eq!(render_picture(&[Part::Text("'".into())]), "''''");
    }

    #[test]
    fn seconds_leave_with_their_separator() {
        assert_eq!(without_seconds("HH:mm:ss"), "HH:mm");
        assert_eq!(without_seconds("h:mm:ss tt"), "h:mm tt");
        assert_eq!(without_seconds("hh:mm:ss tt"), "hh:mm tt");
        assert_eq!(without_seconds("tt h:mm:ss"), "tt h:mm");
        assert_eq!(without_seconds("HH.mm.ss"), "HH.mm");
        assert_eq!(without_seconds("HH時mm分ss秒"), "HH時mm分");
        assert_eq!(without_seconds("H 'h' mm 'min' ss 's'"), "H 'h' mm 'min'");
        assert_eq!(without_seconds("HH:mm"), "HH:mm");
    }

    #[test]
    fn date_pictures_format_every_field() {
        let date = NaiveDate::from_ymd_opt(2026, 3, 7).unwrap();
        assert_eq!(Dates::REGION.format_picture(&date, "yyyy-MM-dd"), "2026-03-07");
        assert_eq!(Dates::REGION.format_picture(&date, "d/M/yy"), "7/3/26");
        assert_eq!(Dates::REGION.format_picture(&date, "dd.MM.yyyy"), "07.03.2026");
        assert_eq!(Dates::REGION.format_picture(&date, "yyyy'年'MM'月'dd'日'"), "2026年03月07日");
        assert_eq!(Dates::REGION.format_picture(&date, "y"), "26");
        assert_eq!(Dates::REGION.format_picture(&date, "'It''s' d"), "It's 7");
        let named = Dates::REGION.format_picture(&date, "ddd dddd MMM MMMM");
        let expected = format!(
            "{} {} {} {}",
            day_name(chrono::Weekday::Sat, true),
            day_name(chrono::Weekday::Sat, false),
            month_name(3, true),
            month_name(3, false)
        );
        assert_eq!(named, expected);
    }

    #[test]
    fn time_pictures_format_12_and_24_hours() {
        let am = |item| sys::locale_info(item);
        let evening = NaiveTime::from_hms_opt(20, 5, 9).unwrap();
        let midnight = NaiveTime::from_hms_opt(0, 0, 0).unwrap();
        assert_eq!(format_time_picture(&evening, "HH:mm:ss"), "20:05:09");
        assert_eq!(format_time_picture(&evening, "H.m.s"), "20.5.9");
        assert_eq!(format_time_picture(&midnight, "HH:mm"), "00:00");
        let pm = am(LocaleItem::PmDesignator).unwrap_or_else(|| "PM".into());
        let morning = am(LocaleItem::AmDesignator).unwrap_or_else(|| "AM".into());
        assert_eq!(format_time_picture(&evening, "h:mm tt"), format!("8:05 {pm}"));
        assert_eq!(format_time_picture(&evening, "hh:mm:ss t"), format!("08:05:09 {}", pm.chars().next().unwrap()));
        assert_eq!(format_time_picture(&midnight, "h:mm tt"), format!("12:00 {morning}"));
    }

    #[test]
    fn dates_and_times_put_the_date_first() {
        let dt = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(9, 30, 15).unwrap();
        let short = short_date_time(&dt);
        let long = date_time(&dt);
        assert!(short.starts_with(&short_date(&dt.date())), "{short}");
        assert!(long.starts_with(&short_date(&dt.date())), "{long}");
        assert!(long.ends_with(&time(&dt.time(), true)), "{long}");
        assert_eq!(short_time(&dt), time(&dt.time(), false));
        assert!(long.contains("15"), "the long time has the seconds: {long}");
        assert!(!short_time(&dt).contains("15"), "the short time has no seconds: {short}");
    }

    #[test]
    fn names_fall_back_to_english_without_a_region() {
        assert_eq!(english_name("Wednesday", true), "Wed");
        assert_eq!(english_name("September", false), "September");
        assert!(!day_name(chrono::Weekday::Mon, false).is_empty());
        assert!(!month_name(13, true).is_empty());
    }

    #[test]
    fn dates_in_a_text_follow_the_language_it_is_in() {
        // The region's own formats where it speaks the language, another language's elsewhere.
        assert_eq!(Dates::of("de", Some("de")), Dates::REGION);
        assert_eq!(Dates::of("es-MX", Some("es")), Dates::REGION);
        assert_eq!(Dates::of("de", Some("en")), Dates(Some("de")));
        assert_eq!(Dates::of("de", None), Dates(Some("de")));

        // English is there on every system.
        let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let english = Dates(Some("en"));
        assert_eq!(english.day_name(chrono::Weekday::Thu, false), "Thursday");
        assert_eq!(english.format(&day, &english.long_date_pattern()), "Thursday, December 17, 2026");
        // Windows has every language ShareX has.
        #[cfg(windows)]
        {
            let german = Dates(Some("de"));
            assert_eq!(german.day_name(chrono::Weekday::Thu, false), "Donnerstag");
            assert_eq!(german.month_name(3, false), "März");
            assert_eq!(german.format(&day, &german.long_date_pattern()), "Donnerstag, 17. Dezember 2026");
            for language in sharex_l10n::LANGUAGES {
                assert!(sys::language_info(language, LocaleItem::DayName(0)).is_some(), "{language}");
            }
        }
    }
}
