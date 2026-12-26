//! The .NET number formats the metadata readers and the directory indexer use, in the invariant culture's digits and separators: `N0`, and the
//! custom patterns `0`, `0.##`, `0.###`, `0.0#`, `00.###` and so on (zeros are required digits, `#` optional ones,
//! a `,` groups the integer part). Rounding is half away from zero from the double's 15 significant digits, as
//! .NET's custom and fixed formats round.

/// `{v:N0}` for a whole number.
pub(super) fn n0(v: u64) -> String {
    format_number(v as f64, "N0")
}

/// `{v:<spec>}` for a double.
pub(crate) fn fmt(v: f64, spec: &str) -> String {
    format_number(v, spec)
}

fn format_number(v: f64, spec: &str) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "∞".into() } else { "-∞".into() };
    }
    let upper = spec.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix('N') {
        let places: usize = rest.parse().unwrap_or(2);
        let (neg, int, frac) = round_digits(v, places);
        let mut s = group(&int);
        if places > 0 {
            s.push('.');
            s.push_str(&frac);
        }
        return signed(neg, s);
    }
    let grouped = spec.contains(',');
    let (int_spec, frac_spec) = spec.split_once('.').unwrap_or((spec, ""));
    let min_int = int_spec.chars().filter(|&c| c == '0').count();
    let required = frac_spec.chars().filter(|&c| c == '0').count();
    let optional = frac_spec.chars().filter(|&c| c == '#').count();
    let (neg, int, mut frac) = round_digits(v, required + optional);
    while frac.len() > required && frac.ends_with('0') {
        frac.pop();
    }
    let int = if int.len() < min_int { format!("{}{int}", "0".repeat(min_int - int.len())) } else { int };
    let int = if min_int == 0 && int == "0" { String::new() } else { int };
    let mut s = if grouped { group(&int) } else { int };
    if !frac.is_empty() {
        s.push('.');
        s.push_str(&frac);
    }
    signed(neg, s)
}

/// A minus sign only when a non-zero digit is shown (.NET writes `-0.001` as `-0` with `0.##`).
fn signed(neg: bool, s: String) -> String {
    if neg && s.chars().any(|c| c.is_ascii_digit() && c != '0') { format!("-{s}") } else { s }
}

/// Groups an integer digit string with commas.
fn group(int_digits: &str) -> String {
    let mut out = String::new();
    let n = int_digits.len();
    for (i, c) in int_digits.chars().enumerate() {
        if i > 0 && (n - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Rounds `v` half away from zero to `places` decimals, from its 15 significant digits: the sign, the integer digits
/// (at least "0") and exactly `places` fraction digits.
fn round_digits(v: f64, places: usize) -> (bool, String, String) {
    let neg = v < 0.0;
    let s = format!("{:.*e}", 14, v.abs());
    let (mant, exp) = s.split_once('e').expect("exponent format");
    let exp: i32 = exp.parse().expect("exponent");
    let mut all: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // The decimal point sits after (exp + 1) of the digits.
    let mut point = exp + 1;
    if point < 0 {
        let mut pad = vec![0u8; (-point) as usize];
        pad.extend(all);
        all = pad;
        point = 0;
    }
    let keep = point as usize + places;
    while all.len() < keep + 1 {
        all.push(0);
    }
    let round_up = all[keep] >= 5;
    all.truncate(keep);
    if round_up {
        let mut i = keep;
        loop {
            if i == 0 {
                all.insert(0, 1);
                point += 1;
                break;
            }
            i -= 1;
            if all[i] == 9 {
                all[i] = 0;
            } else {
                all[i] += 1;
                break;
            }
        }
    }
    let p = point as usize;
    let int: String = all[..p].iter().map(|d| (d + b'0') as char).collect();
    let frac: String = all[p..].iter().map(|d| (d + b'0') as char).collect();
    let int = int.trim_start_matches('0').to_string();
    (neg, if int.is_empty() { "0".into() } else { int }, frac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn n0_groups_thousands() {
        assert_eq!(n0(0), "0");
        assert_eq!(n0(999), "999");
        assert_eq!(n0(1_234_567), "1,234,567");
    }

    #[test]
    fn custom_patterns_round_half_away_from_zero() {
        assert_eq!(fmt(1.005, "0.##"), "1.01");
        assert_eq!(fmt(2.5, "0"), "3");
        assert_eq!(fmt(1.0, "0.##"), "1");
        assert_eq!(fmt(1.2, "0.0#"), "1.2");
        assert_eq!(fmt(1.0, "0.0#"), "1.0");
        assert_eq!(fmt(1.23456, "0.###"), "1.235");
        assert_eq!(fmt(5.5, "00.###"), "05.5");
        assert_eq!(fmt(-0.0001, "0.##"), "0");
        assert_eq!(fmt(-1.25, "0.#"), "-1.3");
        assert_eq!(fmt(0.999, "0.##"), "1");
    }
}
