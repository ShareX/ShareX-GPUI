//! A settings window's number box (`NumericUpDown.form-control`): what typed text stores, what the box shows once it
//! is left, and what its spinner does. Avalonia's `NumericUpDown`, as ShareX sets it up in both settings windows
//! (`ClipValueToMinMax` off, `ParsingNumberStyle` `NumberStyles.Any`, no `FormatString`), keeps a `decimal? Value`
//! of its own beside its text:
//!
//! - Every change of the text is parsed (`SyncTextAndValueProperties(updateValueFromText: true)`). A number inside
//!   `Minimum..Maximum` that differs from `Value` becomes `Value`, and the setting bound to it is stored at once.
//!   A number outside the range, or text that isn't a number, throws inside the control (`ValidateMinMax`,
//!   `InvalidDataException`): nothing is stored, `Value` stays, and the spinner stops (`ValidSpinDirection.None`).
//!   Empty text makes `Value` null.
//! - Losing the focus (`OnLostFocus`: Tab, a click elsewhere, and the window being deactivated, which clears
//!   Avalonia's keyboard focus) commits the text the same way and then shows `Value` (`forceTextUpdate`): typed
//!   `500` in a 0..100 box that held `50` shows `50` again, and `abc` shows the last number. Enter commits without
//!   rewriting the text.
//! - `Value` is shown as `decimal.ToString()`: the digits after the point that were typed stay (`2.50`), group
//!   separators, a `+`, leading zeros and an exponent don't.
//! - A spinner button steps `Value` by the increment, clamped to the range; with no `Value`, up goes to `Minimum`
//!   and down to `Maximum`. A button does nothing at its end of the range (`SetValidSpinDirection`).

use std::cmp::Ordering;
use std::fmt;

/// The most digits after the point a `decimal` keeps.
const MAX_SCALE: u32 = 28;
/// `decimal.MaxValue`'s mantissa (2^96 - 1).
const MAX_MANTISSA: i128 = (1 << 96) - 1;

/// A number as a .NET `decimal` holds it: `mantissa / 10^scale`. The scale is kept, so `2.50` and `2.5` are the same
/// number but show differently.
#[derive(Clone, Copy, Debug)]
pub struct Decimal {
    mantissa: i128,
    scale: u32,
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Decimal {}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let scale = self.scale.max(other.scale);
        // Both mantissas fit 96 bits and a scale is at most 28, so the widened values fit an i128 only up to 10^9 more;
        // compare by sign and then digits when they don't.
        match (self.widen(scale), other.widen(scale)) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => self.to_f64().total_cmp(&other.to_f64()),
        }
    }
}

impl Decimal {
    pub const ZERO: Decimal = Decimal { mantissa: 0, scale: 0 };

    /// A whole number.
    pub const fn whole(v: i64) -> Self {
        Decimal { mantissa: v as i128, scale: 0 }
    }

    /// `mantissa / 10^scale` (`with_scale(10, 1)` is `1.0`), the way C# writes `1.0m`.
    pub const fn with_scale(mantissa: i64, scale: u32) -> Self {
        assert!(scale <= MAX_SCALE);
        Decimal { mantissa: mantissa as i128, scale }
    }

    /// The mantissa at a larger `scale`, if it fits.
    fn widen(self, scale: u32) -> Option<i128> {
        10i128.checked_pow(scale - self.scale).and_then(|f| self.mantissa.checked_mul(f))
    }

    pub fn to_f64(self) -> f64 {
        // Through the text, so `0.1` is the closest double to 0.1 rather than 1 / 10 computed in doubles.
        self.to_string().parse().unwrap_or(0.0)
    }

    /// A stored value as the box's `Value` takes it from the setting (an `int`, or a `float` cast to `decimal`): its
    /// shortest text, so `0.5` keeps one digit after the point. Not a finite number: zero.
    pub fn from_f64(v: f64) -> Self {
        if !v.is_finite() {
            return Decimal::ZERO;
        }
        Decimal::parse(&format!("{v}")).unwrap_or(Decimal::ZERO)
    }

    /// The same number with at least `scale` digits after the point (`2` becomes `2.0` for 1), when it fits.
    pub fn with_min_scale(self, scale: u32) -> Self {
        if self.scale >= scale {
            return self;
        }
        match self.widen(scale) {
            Some(mantissa) if mantissa.abs() <= MAX_MANTISSA => Decimal { mantissa, scale },
            _ => self,
        }
    }

    /// A `float` setting as the box's `Value` takes it (`(decimal)value`, which .NET 11 converts exactly): 0.3f is
    /// 0.300000011920928955078125, and a value with more than 28 digits after the point is rounded to 28.
    pub fn from_f32(v: f32) -> Self {
        if !v.is_finite() {
            return Decimal::ZERO;
        }
        // Rust formats a float exactly to the digits asked for; past 40 there's nothing a `decimal` keeps.
        let text = format!("{:.40}", f64::from(v));
        let d = Decimal::parse(text.trim_end_matches('0')).unwrap_or(Decimal::ZERO);
        if d.mantissa == 0 { Decimal::ZERO } else { d }
    }

    /// `decimal.TryParse(text, NumberStyles.Any, NumberFormatInfo)` with the en-US number format (C# uses the current
    /// culture's; a typed decimal comma is made a point before, [`set_decimal_comma`]): white space around it, a sign
    /// before or after it, parentheses for a negative number, a `$`, `,` between the digits before the point, a `.` and
    /// an exponent. `None` for anything else, and for a number a `decimal` can't hold.
    pub fn parse(text: &str) -> Option<Self> {
        let is_white = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r');
        // A trailing NUL is ignored, as .NET's number parser does.
        let s = text.trim_end_matches('\0').trim_matches(is_white);
        let mut chars = s.chars().peekable();
        let mut negative = false;
        let mut signed = false;
        let mut parens = false;
        let mut currency = false;
        // Before the digits: a sign, `(` and `$`, in any order, each once. White space may follow `$`, but not a sign
        // or `(` unless a `$` came too (en-US `NumberNegativePattern` is 1).
        loop {
            match chars.peek().copied() {
                Some('+') | Some('-') if !signed && !parens => {
                    negative = chars.next() == Some('-');
                    signed = true;
                }
                Some('(') if !signed && !parens => {
                    chars.next();
                    parens = true;
                }
                Some('$') if !currency => {
                    chars.next();
                    currency = true;
                }
                Some(c) if is_white(c) && (!(signed || parens) || currency) => {
                    chars.next();
                }
                _ => break,
            }
        }
        let mut digits = String::new();
        let mut scale: i64 = 0;
        let mut any_digit = false;
        let mut point = false;
        while let Some(&c) = chars.peek() {
            match c {
                '0'..='9' => {
                    any_digit = true;
                    digits.push(c);
                    if point {
                        scale += 1;
                    }
                }
                ',' if any_digit && !point => {}
                '.' if !point => point = true,
                _ => break,
            }
            chars.next();
        }
        if !any_digit {
            return None;
        }
        let mut exponent: i64 = 0;
        if matches!(chars.peek(), Some('e') | Some('E')) {
            let mut look = chars.clone();
            look.next();
            let exp_negative = match look.peek() {
                Some('-') => {
                    look.next();
                    true
                }
                Some('+') => {
                    look.next();
                    false
                }
                _ => false,
            };
            let mut exp_digits = String::new();
            while let Some(&c) = look.peek() {
                if !c.is_ascii_digit() {
                    break;
                }
                exp_digits.push(c);
                look.next();
            }
            // An `e` without digits isn't an exponent, and the text left over makes it no number.
            if !exp_digits.is_empty() {
                let e: i64 = exp_digits.parse().unwrap_or(i64::MAX / 2).min(1000);
                exponent = if exp_negative { -e } else { e };
                chars = look;
            }
        }
        // After the digits: a sign (unless there was one), `)` closing a `(`, `$`, white space.
        let mut closed = !parens;
        for c in chars {
            match c {
                '+' | '-' if !signed && !parens => {
                    negative = c == '-';
                    signed = true;
                }
                ')' if !closed => closed = true,
                '$' if !currency => currency = true,
                c if is_white(c) => {}
                _ => return None,
            }
        }
        if !closed {
            return None;
        }
        negative |= parens;
        Decimal::from_digits(negative, &digits, scale - exponent)
    }

    /// `digits / 10^scale`, with a scale below zero multiplying it, rounded to 28 digits after the point.
    fn from_digits(negative: bool, digits: &str, mut scale: i64) -> Option<Self> {
        let mut digits = digits.trim_start_matches('0').to_string();
        if scale < 0 {
            if !digits.is_empty() {
                digits.extend(std::iter::repeat_n('0', (-scale) as usize));
            }
            scale = 0;
        }
        // Too many digits after the point, or more than the mantissa holds: round digits off after the point, halves
        // to even, as `decimal` does (`100.0000000000000000000000000001` is 100 with 26 zeros after the point).
        let mut drop = (scale - i64::from(MAX_SCALE)).max(0) as usize;
        loop {
            let rounded = round_off(&digits, drop);
            let mantissa = (rounded.len() <= 30).then(|| if rounded.is_empty() { Some(0) } else { rounded.parse::<i128>().ok() }).flatten();
            match mantissa {
                Some(m) if m <= MAX_MANTISSA => {
                    let scale = (scale - drop as i64) as u32;
                    return Some(Decimal { mantissa: if negative { -m } else { m }, scale });
                }
                // A whole number past `decimal.MaxValue`.
                _ if drop as i64 >= scale => return None,
                _ => drop += 1,
            }
        }
    }

    /// `self + other`, at the larger scale (as `decimal` adds), with digits after the point rounded off when the sum
    /// doesn't fit (8 + 0.0010000000474974513053894043 is 8.001000000047497451305389404); `None` past what a
    /// `decimal` holds.
    pub fn checked_add(self, other: Decimal) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let mantissa = self.widen(scale)?.checked_add(other.widen(scale)?)?;
        if mantissa.abs() <= MAX_MANTISSA {
            return Some(Decimal { mantissa, scale });
        }
        Decimal::from_digits(mantissa < 0, &mantissa.unsigned_abs().to_string(), i64::from(scale))
    }

    pub fn negate(self) -> Self {
        Decimal { mantissa: -self.mantissa, scale: self.scale }
    }

    /// `Math.Clamp(self, min, max)`: an end of the range is returned as it is.
    pub fn clamp(self, min: Decimal, max: Decimal) -> Self {
        if self < min {
            min
        } else if self > max {
            max
        } else {
            self
        }
    }
}

/// `digits` without its last `drop` digits, rounded halves to even.
fn round_off(digits: &str, drop: usize) -> String {
    if drop == 0 {
        return digits.to_string();
    }
    let (keep, dropped) = digits.split_at(digits.len().saturating_sub(drop));
    let dropped = format!("{}{dropped}", "0".repeat(drop - dropped.len()));
    let first = dropped.as_bytes()[0] - b'0';
    let rest = dropped[1..].bytes().any(|b| b != b'0');
    let keep_odd = keep.bytes().last().is_some_and(|b| (b - b'0') % 2 == 1);
    if first > 5 || (first == 5 && (rest || keep_odd)) { increment(keep) } else { keep.to_string() }
}

/// The decimal digits of `digits` plus one.
fn increment(digits: &str) -> String {
    let mut out: Vec<u8> = digits.bytes().collect();
    for d in out.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return String::from_utf8(out).unwrap_or_default();
        }
    }
    let mut s = String::from("1");
    s.push_str(&String::from_utf8(out).unwrap_or_default());
    s
}

impl fmt::Display for Decimal {
    /// `decimal.ToString()` (format `G`, en-US): a `-` when below zero, the digits, and `scale` digits after a `.`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = self.mantissa.unsigned_abs().to_string();
        let scale = self.scale as usize;
        let digits = if digits.len() <= scale { format!("{}{digits}", "0".repeat(scale + 1 - digits.len())) } else { digits };
        let (whole, fraction) = digits.split_at(digits.len() - scale);
        if self.mantissa < 0 {
            f.write_str("-")?;
        }
        f.write_str(whole)?;
        if !fraction.is_empty() {
            write!(f, ".{fraction}")?;
        }
        Ok(())
    }
}

/// Whether the region writes decimals with a comma ([`set_decimal_comma`]).
static DECIMAL_COMMA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tells the number boxes that the region writes decimals with a comma: `1,5` typed in one is one and a half there, not
/// 15 with a digit group. The boxes show a point everywhere, which is read as one everywhere too.
pub fn set_decimal_comma(comma: bool) {
    DECIMAL_COMMA.store(comma, std::sync::atomic::Ordering::Relaxed);
}

/// Typed text with its decimal comma as a point, where the region writes one.
fn with_point(text: &str, comma: bool) -> std::borrow::Cow<'_, str> {
    // More than one comma is no number there. A point beside a comma groups digits (`1.234,5`).
    if comma && text.matches(',').count() == 1 { text.replace('.', "").replace(',', ".").into() } else { text.into() }
}

/// The finite number typed in a box that takes decimals.
pub fn typed_number(text: &str) -> Option<f64> {
    with_point(text.trim(), DECIMAL_COMMA.load(std::sync::atomic::Ordering::Relaxed)).parse().ok().filter(|v: &f64| v.is_finite())
}

/// The state a settings number box keeps besides its text: `NumericUpDown.Value`, whether the text typed last was
/// refused (the spinner is stopped until the box is left), and whether it was being edited at the last render.
#[derive(Clone, Debug)]
pub struct NumberBox {
    value: Option<Decimal>,
    min: Decimal,
    max: Decimal,
    refused: bool,
    editing: bool,
    /// The setting is a `float` ([`NumberBox::single`]).
    single: bool,
    /// The setting is a `decimal` read from the settings file ([`NumberBox::json_decimal`]).
    json_decimal: bool,
    /// The box's binding reads the setting back after a change ([`NumberBox::read_back`]).
    read_back: bool,
    /// The setting's value as the box last knew it: what it opened with, what typing or the spinner stored, or a
    /// change it took from somewhere else.
    seen: f64,
}

impl NumberBox {
    /// A box over a setting that holds `stored`, for numbers `min..=max`.
    pub fn new(stored: f64, min: f64, max: f64) -> Self {
        let (min, max) = (Decimal::from_f64(min), Decimal::from_f64(max));
        NumberBox { value: Some(Decimal::from_f64(stored)), min, max: max.max(min), refused: false, editing: false, single: false, json_decimal: false, read_back: false, seen: stored }
    }

    /// The setting is a `float`: its value is taken as `(decimal)value` ([`Decimal::from_f32`]), so a box over 0.3f
    /// shows 0.300000011920928955078125 and steps from it, as the C# box does.
    pub fn single(mut self) -> Self {
        self.single = true;
        self.value = Some(self.decimal(self.seen));
        self
    }

    /// The setting is a `decimal`, which the C# app reads from its settings file as Json.NET wrote it, with at least
    /// one digit after the point (`0.0`, `2.0`): a `decimal` keeps those digits, so the box shows them.
    pub fn json_decimal(mut self) -> Self {
        self.json_decimal = true;
        self.value = Some(self.decimal(self.seen));
        self
    }

    /// The box is bound to a view-model property that returns the setting (`public decimal UploadLimit { get =>
    /// Settings.UploadLimit; set => SetSetting(...) }`): the property raises a change when the stored `int` changed, and
    /// the binding then puts what the getter returns into `Value` ([`NumberBox::spun`]). A bound value that keeps what
    /// it was given (Task and Destination settings) doesn't read back.
    pub fn read_back(mut self) -> Self {
        self.read_back = true;
        self
    }

    fn decimal(&self, stored: f64) -> Decimal {
        if self.single {
            Decimal::from_f32(stored as f32)
        } else if self.json_decimal {
            Decimal::from_f64(stored).with_min_scale(1)
        } else {
            Decimal::from_f64(stored)
        }
    }

    /// The box's value as a number, for screen readers.
    pub fn value(&self) -> Option<f64> {
        self.value.map(Decimal::to_f64)
    }

    /// The text of the box's value (empty without one).
    pub fn text(&self) -> String {
        self.value.map(|v| v.to_string()).unwrap_or_default()
    }

    /// The text was changed by typing: the number to store, if it is one inside the range that differs from the box's
    /// value. Empty text leaves the box without a value and stores nothing (D079: C#'s Task settings store 0).
    pub fn typed(&mut self, text: &str) -> Option<f64> {
        if text.is_empty() {
            self.refused = false;
            self.value = None;
            return None;
        }
        let text = with_point(text, DECIMAL_COMMA.load(std::sync::atomic::Ordering::Relaxed));
        match Decimal::parse(&text).filter(|v| *v >= self.min && *v <= self.max) {
            Some(v) => {
                self.refused = false;
                if self.value == Some(v) {
                    return None;
                }
                self.value = Some(v);
                Some(v.to_f64())
            }
            None => {
                self.refused = true;
                None
            }
        }
    }

    /// Enter (`OnKeyDown`, `CommitInput()` without rewriting the text): the text was already committed as it was
    /// typed, so only the spinner follows the box's value again.
    pub fn entered(&mut self) {
        self.refused = false;
    }

    /// The box was left (`OnLostFocus`, after the text was committed as it was typed): the text it shows now.
    fn left(&mut self) -> String {
        self.refused = false;
        self.text()
    }

    /// Typing or the spinner stored a number, which the setting now holds as `stored` (an int setting keeps 2 of 2.5):
    /// that is no change from somewhere else, so the box keeps its own value.
    pub fn stored_here(&mut self, stored: f64) {
        self.seen = stored;
    }

    /// A spinner button stored a number, which the setting now holds as `stored`, and the box shows `text`: the text to
    /// show after the binding has read the setting back. When the stored number changed, the binding puts it into
    /// `Value` (an `int` setting keeps 3 of 3.5, and `13` replaces `13.0`): the box shows it at once if it is another
    /// number than the step gave, and the plain `13` once the box is left. Typed text isn't replaced this way: typing
    /// `250.5` stores 250 and leaves the box on `250.5`.
    pub fn spun(&mut self, stored: f64, text: String) -> String {
        let changed = stored != self.seen && !(stored.is_nan() && self.seen.is_nan());
        self.seen = stored;
        if self.read_back && changed {
            let plain = self.decimal(stored);
            let other = self.value != Some(plain);
            self.value = Some(plain);
            if other {
                return plain.to_string();
            }
        }
        text
    }

    /// The text to put in the box on a render where the setting holds `stored` and the box is `editing` (focused in
    /// the active window), if it should change:
    /// - the setting was changed somewhere else (another row or window, a section turned on) while the box isn't being
    ///   edited: the box takes it as its value and shows it. A change while it is being edited waits until it is left;
    /// - the box was left since the last render (Tab, a click elsewhere, or its window deactivated, which clears
    ///   Avalonia's keyboard focus too): it shows its value ([`NumberBox::left`]).
    pub fn render(&mut self, stored: f64, editing: bool) -> Option<String> {
        let left = self.editing && !editing;
        self.editing = editing;
        if !editing && stored != self.seen && !(stored.is_nan() && self.seen.is_nan()) {
            self.seen = stored;
            self.refused = false;
            self.value = Some(self.decimal(stored));
            return Some(self.text());
        }
        left.then(|| self.left())
    }

    /// Whether the spinner's up (`up`) or down button steps the box (`SetValidSpinDirection`): not while typed text
    /// is refused, and not at that end of the range.
    pub fn can_spin(&self, up: bool) -> bool {
        if self.refused {
            return false;
        }
        match self.value {
            None => true,
            Some(v) if up => v < self.max,
            Some(v) => v > self.min,
        }
    }

    /// A spinner button (or a screen reader's Increment or Decrement) stepped the box by `step`: the number to store
    /// and the text to show, or `None` when the button does nothing.
    pub fn spin(&mut self, up: bool, step: Decimal) -> Option<(f64, String)> {
        if !self.can_spin(up) {
            return None;
        }
        let next = match self.value {
            None if up => self.min,
            None => self.max,
            Some(v) => v.checked_add(if up { step } else { step.negate() }).unwrap_or(if up { self.max } else { self.min }).clamp(self.min, self.max),
        };
        self.value = Some(next);
        Some((next.to_f64(), next.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap_or_else(|| panic!("{text} is a number"))
    }

    #[test]
    fn text_is_read_as_decimal_parse_reads_it_with_number_styles_any() {
        for (text, shown) in [
            ("5", "5"),
            ("  42 ", "42"),
            ("+7", "7"),
            ("-3", "-3"),
            ("3-", "-3"),
            ("(12)", "-12"),
            ("$5", "5"),
            ("1,000", "1000"),
            ("1,0,0", "100"),
            ("5,", "5"),
            ("007", "7"),
            ("2.50", "2.50"),
            (".5", "0.5"),
            ("5.", "5"),
            ("1e2", "100"),
            ("1.50e1", "15.0"),
            ("15E-1", "1.5"),
            ("-0", "0"),
            ("$ 5", "5"),
            ("-$ 5", "-5"),
            ("5 -", "-5"),
            ("0.00", "0.00"),
            ("0.12345678901234567890123456785", "0.1234567890123456789012345678"),
            ("0.12345678901234567890123456789", "0.1234567890123456789012345679"),
        ] {
            assert_eq!(d(text).to_string(), shown, "{text}");
        }
        for text in ["", " ", "abc", "1e", "1.2.3", ",5", "--5", "5-5", "(5", "inf", "NaN", "0x10", "1 000", "１２", "- 5", "( 5)"] {
            assert!(Decimal::parse(text).is_none(), "{text:?} is no number");
        }
        // Past `decimal.MaxValue` is no number either; digits after the point that don't fit are rounded off.
        assert!(Decimal::parse("79228162514264337593543950335").is_some());
        assert!(Decimal::parse("79228162514264337593543950336").is_none());
        assert_eq!(d("100.0000000000000000000000000001").to_string(), "100.00000000000000000000000000");
    }

    #[test]
    fn a_decimal_comma_is_read_where_the_region_writes_one() {
        for (text, point, comma) in [("1,5", "1,5", "1.5"), ("1.5", "1.5", "1.5"), ("1.234,5", "1.234,5", "1234.5"), ("-0,25", "-0,25", "-0.25"), ("1,2,3", "1,2,3", "1,2,3"), ("12", "12", "12")] {
            assert_eq!((with_point(text, false), with_point(text, true)), (point.into(), comma.into()), "{text}");
        }
        assert_eq!(typed_number(" 2.5 "), Some(2.5));
        assert_eq!([typed_number("x"), typed_number("1e999")], [None, None]);
    }

    #[test]
    fn decimals_compare_by_value_and_keep_their_scale() {
        assert_eq!(d("2.50"), d("2.5"));
        assert!(d("10") > d("9.99"));
        assert_eq!(d("0.1").checked_add(d("0.2")).map(|v| v.to_string()).as_deref(), Some("0.3"));
        assert_eq!(d("50.50").checked_add(Decimal::whole(1)).map(|v| v.to_string()).as_deref(), Some("51.50"));
        // A sum that doesn't fit at its scale loses digits after the point, as .NET 11 adds (checked with `dotnet run`).
        assert_eq!(Decimal::from_f32(0.001).checked_add(d("8.0")).map(|v| v.to_string()).as_deref(), Some("8.001000000047497451305389404"));
        assert_eq!(Decimal::from_f64(0.5).to_string(), "0.5");
        assert_eq!(Decimal::from_f64(100.0).to_string(), "100");
        assert_eq!(Decimal::from_f64(f64::from(i32::MIN)).to_string(), "-2147483648");
        // A float converts exactly, as .NET 11's `(decimal)float` does (checked with `dotnet run`).
        assert_eq!(Decimal::from_f32(0.3).to_string(), "0.300000011920928955078125");
        assert_eq!(Decimal::from_f32(2.9).to_string(), "2.900000095367431640625");
        assert_eq!(Decimal::from_f32(3.0).to_string(), "3");
        assert_eq!(Decimal::from_f32(0.001).to_string(), "0.0010000000474974513053894043");
        assert_eq!(Decimal::from_f32(1e-10).to_string(), "0.0000000001000000013351431960");
        assert_eq!(Decimal::from_f32(1e-30).to_string(), "0");
    }

    #[test]
    fn a_number_outside_the_range_or_no_number_stores_nothing_and_shows_the_last_value_once_left() {
        let mut b = NumberBox::new(20.0, 0.0, 100.0);
        // Typing 500 stores 5, then 50; 500 is refused, so leaving the box shows 50.
        assert_eq!(b.typed("5"), Some(5.0));
        assert_eq!(b.typed("50"), Some(50.0));
        assert_eq!(b.typed("500"), None);
        assert_eq!(b.left(), "50");
        // Text that isn't a number keeps the value it had.
        assert_eq!(b.typed("50x"), None);
        assert_eq!(b.left(), "50");
        // Below the minimum is refused too: in a 50..500 box, 3 and 30 store nothing and 300 does.
        let mut b = NumberBox::new(100.0, 50.0, 500.0);
        assert_eq!(b.typed("3"), None);
        assert_eq!(b.typed("30"), None);
        assert_eq!(b.typed("300"), Some(300.0));
        assert_eq!(b.left(), "300");
    }

    #[test]
    fn a_committed_number_shows_as_decimal_to_string() {
        let mut b = NumberBox::new(5.0, 0.0, 1000.0);
        assert_eq!(b.typed("1,000"), Some(1000.0));
        assert_eq!(b.left(), "1000");
        assert_eq!(b.typed("+0012"), Some(12.0));
        assert_eq!(b.left(), "12");
        assert_eq!(b.typed("2.50"), Some(2.5));
        assert_eq!(b.left(), "2.50");
        // The same number in another form isn't a change, so the box keeps the form it had.
        let mut b = NumberBox::new(50.0, 0.0, 100.0);
        assert_eq!(b.typed("50.0"), None);
        assert_eq!(b.left(), "50");
    }

    #[test]
    fn empty_text_leaves_the_box_empty_and_stores_nothing() {
        let mut b = NumberBox::new(7.0, 1.0, 10.0);
        assert_eq!(b.typed(""), None);
        assert_eq!(b.left(), "");
        // With no value, up goes to the minimum and down to the maximum.
        assert_eq!(b.spin(true, Decimal::whole(1)), Some((1.0, "1".into())));
        b.typed("");
        assert_eq!(b.spin(false, Decimal::whole(1)), Some((10.0, "10".into())));
        // Emptying a box stores nothing, in Task settings too (D079), and the box stays empty once left.
        let mut b = NumberBox::new(150.0, 100.0, 200000.0);
        b.render(150.0, true);
        assert_eq!(b.typed(""), None);
        assert_eq!(b.render(150.0, false).as_deref(), Some(""));
        // White space alone is no number, not empty text.
        let mut b = NumberBox::new(7.0, 1.0, 10.0);
        assert_eq!(b.typed(" "), None);
        assert!(!b.can_spin(true));
        assert_eq!(b.left(), "7");
    }

    #[test]
    fn the_spinner_steps_the_boxs_value_and_stops_at_the_ends_and_while_text_is_refused() {
        let mut b = NumberBox::new(4.0, 0.0, 5.0);
        assert_eq!(b.spin(true, Decimal::whole(1)), Some((5.0, "5".into())));
        assert!(!b.can_spin(true));
        assert_eq!(b.spin(true, Decimal::whole(1)), None);
        assert!(b.can_spin(false));
        // A step past an end lands on the end.
        let mut b = NumberBox::new(0.05, 0.0, 86400.0);
        assert_eq!(b.spin(false, d("0.1")), Some((0.0, "0".into())));
        let mut b = NumberBox::new(1.0, 0.0, 86400.0);
        assert_eq!(b.spin(true, d("0.1")), Some((1.1, "1.1".into())));
        // Typed text that is refused stops both buttons until the box is left.
        let mut b = NumberBox::new(3.0, 0.0, 5.0);
        b.typed("9");
        assert!(!b.can_spin(true) && !b.can_spin(false));
        assert_eq!(b.spin(false, Decimal::whole(1)), None);
        b.left();
        assert_eq!(b.spin(false, Decimal::whole(1)), Some((2.0, "2".into())));
        // Enter keeps the refused text but lets the spinner step from the box's value again.
        b.typed("9");
        b.entered();
        assert!(b.can_spin(true) && b.can_spin(false));
        assert_eq!(b.spin(true, Decimal::whole(1)), Some((3.0, "3".into())));
        // The step is from the box's value, which can differ from what an int setting stored (2.5 stores 2).
        let mut b = NumberBox::new(1.0, 0.0, 10.0);
        b.typed("2.5");
        assert_eq!(b.spin(true, Decimal::whole(1)).map(|(_, t)| t).as_deref(), Some("3.5"));
    }

    #[test]
    fn a_box_that_reads_its_setting_back_shows_the_plain_number_once_left_and_when_a_step_lands_between() {
        let one = Decimal::with_scale(10, 1);
        // Measured on the C# Application settings (#1371): 12 stepped up shows 13.0, and once the box is left it shows 13.
        let mut b = NumberBox::new(12.0, 0.0, 100.0).read_back();
        let (stored, text) = b.spin(true, one).unwrap();
        assert_eq!(b.spun(stored, text).as_str(), "13.0");
        assert_eq!(b.render(13.0, true), None);
        assert_eq!(b.render(13.0, false).as_deref(), Some("13"));
        // The next step is from 13.
        assert_eq!(b.spin(true, one).map(|(_, t)| t).as_deref(), Some("14.0"));
        // 251.5 typed stores 251; up gives 252.5, which the setting keeps as 252, and the box then shows 252.
        let mut b = NumberBox::new(200.0, 50.0, 500.0).read_back();
        assert_eq!(b.typed("251.5"), Some(251.5));
        b.stored_here(251.0);
        let (_, text) = b.spin(true, one).unwrap();
        assert_eq!(b.spun(252.0, text), "252");
        // A box that doesn't read back keeps the step's own form.
        let mut b = NumberBox::new(12.0, 0.0, 100.0);
        let (stored, text) = b.spin(true, one).unwrap();
        assert_eq!(b.spun(stored, text), "13.0");
        assert_eq!(b.render(13.0, true), None);
        assert_eq!(b.render(13.0, false).as_deref(), Some("13.0"));
        // A step that stores nothing new (the setting already held it) leaves the box as it is.
        let mut b = NumberBox::new(5.0, 0.0, 5.0).read_back();
        assert_eq!(b.spin(true, one), None);
    }

    #[test]
    fn a_disabled_spinner_button_leaves_the_boxs_text_as_it_is() {
        // At the end of the range the button is disabled and steps nothing (#1371).
        let one = Decimal::with_scale(10, 1);
        let mut b = NumberBox::new(4.0, 0.0, 5.0).read_back();
        let (stored, text) = b.spin(true, one).unwrap();
        assert_eq!(b.spun(stored, text), "5.0");
        assert!(!b.can_spin(true));
        assert_eq!(b.spin(true, one), None);
        assert_eq!(b.render(5.0, true), None);
        assert_eq!(b.text(), "5");
    }

    #[test]
    fn a_step_of_one_point_zero_keeps_its_scale_as_avalonias_default_increment_does() {
        let one = Decimal::with_scale(10, 1);
        assert_eq!(one.to_string(), "1.0");
        assert_eq!(one, Decimal::whole(1));
        // Avalonia's `NumericUpDown.Increment` defaults to `1.0m`: 150 stepped up shows 151.0, and down 149.0.
        let mut b = NumberBox::new(150.0, 1.0, 10000.0);
        assert_eq!(b.spin(true, one), Some((151.0, "151.0".into())));
        assert_eq!(b.spin(false, one), Some((150.0, "150.0".into())));
        assert_eq!(b.spin(false, one), Some((149.0, "149.0".into())));
        // The stored number is the same one as a step of 1 stores.
        let mut whole = NumberBox::new(150.0, 1.0, 10000.0);
        assert_eq!(whole.spin(true, Decimal::whole(1)), Some((151.0, "151".into())));
        // Typed `150` is a decimal with no digits after the point, and the step adds one.
        let mut b = NumberBox::new(7.0, 1.0, 10000.0);
        assert_eq!(b.typed("150"), Some(150.0));
        assert_eq!(b.spin(true, one), Some((151.0, "151.0".into())));
        // Typed `2.50` keeps its two digits, which a step of 1.0 keeps too.
        assert_eq!(b.typed("2.50"), Some(2.5));
        assert_eq!(b.spin(true, one), Some((3.5, "3.50".into())));
        // A setting changed elsewhere (Reset) shows as the stored number, with no digits after the point.
        assert_eq!(b.render(150.0, false).as_deref(), Some("150"));
        // Empty: up goes to the minimum and down to the maximum, as the range was written (`Minimum="1"`).
        b.typed("");
        assert_eq!(b.spin(true, one), Some((1.0, "1".into())));
        b.typed("");
        assert_eq!(b.spin(false, one), Some((10000.0, "10000".into())));
        // A step that reaches the end shows the end's own scale, and up is stopped there.
        let mut b = NumberBox::new(499.0, 50.0, 500.0);
        assert_eq!(b.spin(true, one), Some((500.0, "500.0".into())));
        assert!(!b.can_spin(true));
        // A step past the end lands on the end as written.
        let mut b = NumberBox::new(499.5, 50.0, 500.0);
        assert_eq!(b.spin(true, one), Some((500.0, "500".into())));
    }

    #[test]
    fn a_box_shows_its_value_once_left_and_a_setting_changed_elsewhere_once_it_isnt_edited() {
        let mut b = NumberBox::new(20.0, 0.0, 100.0);
        assert_eq!(b.render(20.0, false), None, "the first render shows what the box opened with");
        assert_eq!(b.render(20.0, true), None, "focused");
        // Typing 500: 50 is stored, 500 is refused; nothing changes the text while the box is being edited.
        assert_eq!(b.typed("50"), Some(50.0));
        b.stored_here(50.0);
        assert_eq!(b.typed("500"), None);
        assert_eq!(b.render(50.0, true), None);
        // Tab, a click elsewhere or another window activated: the box shows its value, once.
        assert_eq!(b.render(50.0, false).as_deref(), Some("50"));
        assert_eq!(b.render(50.0, false), None);
        // Another window stored 70 while this box was being edited: it waits until the box is left.
        b.render(50.0, true);
        b.typed("5");
        b.stored_here(5.0);
        assert_eq!(b.render(70.0, true), None);
        assert_eq!(b.render(70.0, false).as_deref(), Some("70"));
        assert!(b.can_spin(true));
        // A float setting's box holds what `(decimal)value` gives, and steps from it: down from 0.3f three times by
        // 0.1 leaves a remainder above 0, so down stays enabled.
        let mut b = NumberBox::new(f64::from(0.3f32), 0.0, 60.0).single();
        assert_eq!(b.text(), "0.300000011920928955078125");
        for _ in 0..3 {
            b.spin(false, d("0.1"));
        }
        assert_eq!(b.text(), "0.000000011920928955078125");
        assert!(b.can_spin(false));
        // Typed 2.5 in an int setting stores 2: that is the box's own change, so leaving it shows 2.5.
        let mut b = NumberBox::new(1.0, 0.0, 10.0);
        b.render(1.0, true);
        assert_eq!(b.typed("2.5"), Some(2.5));
        b.stored_here(2.0);
        assert_eq!(b.render(2.0, false).as_deref(), Some("2.5"));
        // A change made somewhere else while the box isn't focused shows at once, and clears refused text.
        let mut b = NumberBox::new(3.0, 0.0, 5.0);
        b.typed("9");
        assert_eq!(b.render(4.0, false).as_deref(), Some("4"));
        assert!(b.can_spin(true));
        // A decimal setting shows what Json.NET wrote, at least one digit after the point, and steps from it; typed
        // text shows as typed.
        let mut b = NumberBox::new(0.0, 0.0, 60.0).json_decimal();
        assert_eq!(b.text(), "0.0");
        b.spin(true, d("0.1"));
        assert_eq!(b.text(), "0.1");
        assert_eq!(b.render(2.0, false).as_deref(), Some("2.0"));
        assert_eq!(NumberBox::new(1.25, 0.0, 60.0).json_decimal().text(), "1.25");
        b.render(2.0, true);
        b.typed("3");
        assert_eq!(b.text(), "3");
    }
}
