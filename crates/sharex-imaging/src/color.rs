//! Color helpers shared by the color pickers and Region Capture's info text (`ColorHelpers`,
//! `CodeMenuEntryPixelInfo`).

use sharex_theme::KNOWN_COLORS;

fn channels(rgb: u32) -> [i32; 3] {
    [(rgb >> 16 & 0xFF) as i32, (rgb >> 8 & 0xFF) as i32, (rgb & 0xFF) as i32]
}

/// `ColorHelpers.FindClosestKnownColor`: the named color with the smallest sum of channel differences. Black wins
/// ties it starts with, then the earlier name.
pub fn closest_known_color(rgb: [u8; 3]) -> &'static str {
    let diff = |c: u32| {
        let k = channels(c);
        (0..3).map(|i| (rgb[i] as i32 - k[i]).abs()).sum::<i32>()
    };
    let mut best = ("Black", 0x000000u32);
    for &(name, c) in KNOWN_COLORS.iter() {
        if diff(c) < diff(best.1) {
            best = (name, c);
        }
    }
    best.0
}

/// `Helpers.GetProperName`: `DarkSlateBlue` becomes `Dark slate blue`.
pub fn proper_name(name: &str) -> String {
    let mut out = String::new();
    let mut number = false;
    for (i, c) in name.chars().enumerate() {
        if i > 0 && (c.is_uppercase() || (!number && c.is_numeric())) {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
        number = c.is_numeric();
    }
    out
}

/// `ColorHelpers.GetColorName`.
pub fn color_name(rgb: [u8; 3]) -> String {
    proper_name(closest_known_color(rgb))
}

/// `ColorHelpers.ColorToCMYK`: cyan, magenta, yellow and key, 0..1.
pub fn to_cmyk(rgb: [u8; 3]) -> [f64; 4] {
    if rgb == [0, 0, 0] {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let c = 1.0 - rgb[0] as f64 / 255.0;
    let m = 1.0 - rgb[1] as f64 / 255.0;
    let y = 1.0 - rgb[2] as f64 / 255.0;
    let k = c.min(m).min(y);
    [(c - k) / (1.0 - k), (m - k) / (1.0 - k), (y - k) / (1.0 - k), k]
}

/// .NET's `Math.Round(value, digits, MidpointRounding.AwayFromZero).ToString()`: no trailing zeros.
fn round_text(value: f64, digits: u32) -> String {
    let f = 10f64.powi(digits as i32);
    let v = (value * f).round() / f;
    let mut s = format!("{v:.*}", digits as usize);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// The byte index of the first `needle` (ASCII) in `haystack` at or after `from`, ignoring ASCII case.
pub(crate) fn find_ignore_case(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// `string.Replace(token, value, StringComparison.OrdinalIgnoreCase)` for an ASCII token.
pub(crate) fn replace_ignore_case(text: &str, token: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    while let Some(i) = find_ignore_case(text, token, last) {
        out.push_str(&text[last..i]);
        out.push_str(value);
        last = i + token.len();
    }
    out.push_str(&text[last..]);
    out
}

/// `CodeMenuEntryPixelInfo.Parse`: `$r255 $g255 $b255 $rHEX $gHEX $bHEX $rhex $ghex $bhex $HEX $hex $c100 $m100
/// $y100 $k100 $name $x $y $n $r1 $g1 $b1` (with `{digits}` after the normalized ones) and the old `$r $g $b`.
pub fn pixel_info(format: &str, rgb: [u8; 3], x: i32, y: i32) -> String {
    let [r, g, b] = rgb;
    let hex = format!("{r:02X}{g:02X}{b:02X}");
    let cmyk = to_cmyk(rgb);
    let pct = |v: f64| round_text(v * 100.0, 2);
    let mut s = format.to_string();
    for (p, w, ic) in [
        ("$r255", r.to_string(), true),
        ("$g255", g.to_string(), true),
        ("$b255", b.to_string(), true),
        ("$rHEX", format!("{r:02X}"), false),
        ("$gHEX", format!("{g:02X}"), false),
        ("$bHEX", format!("{b:02X}"), false),
        ("$rhex", format!("{r:02x}"), true),
        ("$ghex", format!("{g:02x}"), true),
        ("$bhex", format!("{b:02x}"), true),
        ("$HEX", hex.clone(), false),
        ("$hex", hex.to_ascii_lowercase(), true),
        ("$c100", pct(cmyk[0]), true),
        ("$m100", pct(cmyk[1]), true),
        ("$y100", pct(cmyk[2]), true),
        ("$k100", pct(cmyk[3]), true),
        ("$name", color_name(rgb), true),
        ("$x", x.to_string(), true),
        ("$y", y.to_string(), true),
        ("$n", "\n".to_string(), true),
    ] {
        s = if ic { replace_ignore_case(&s, p, &w) } else { s.replace(p, &w) };
    }
    for (entry, value) in [("$r1", r), ("$g1", g), ("$b1", b)] {
        // `$r1{digits}`.
        loop {
            let lower = s.to_ascii_lowercase();
            let Some(start) = lower.find(&format!("{entry}{{")) else { break };
            let open = start + entry.len() + 1;
            let Some(len) = s[open..].find('}') else { break };
            let digits = s[open..open + len].trim().parse::<i32>().unwrap_or(0).clamp(0, 15) as u32;
            s.replace_range(start..open + len + 1, &round_text(value as f64 / 255.0, digits));
        }
        s = replace_ignore_case(&s, entry, &round_text(value as f64 / 255.0, 3));
    }
    for (p, v) in [("$r", r), ("$g", g), ("$b", b)] {
        s = replace_ignore_case(&s, p, &v.to_string());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_names() {
        assert_eq!(color_name([255, 0, 0]), "Red");
        assert_eq!(color_name([0, 0, 0]), "Black");
        assert_eq!(color_name([72, 61, 140]), "Dark slate blue");
        // Aqua and Cyan are the same color; the earlier name wins.
        assert_eq!(closest_known_color([0, 255, 255]), "Aqua");
        assert_eq!(proper_name("LightGoldenrodYellow"), "Light goldenrod yellow");
    }

    #[test]
    fn cmyk() {
        assert_eq!(to_cmyk([0, 0, 0]), [0.0, 0.0, 0.0, 1.0]);
        let c = to_cmyk([255, 0, 0]);
        assert_eq!(c, [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn default_custom_info_text() {
        let text = pixel_info("X: $x, Y: $y$nR: $r, G: $g, B: $b$nHex: $hex", [242, 60, 60], 10, -20);
        assert_eq!(text, "X: 10, Y: -20\nR: 242, G: 60, B: 60\nHex: f23c3c");
    }

    #[test]
    fn all_codes() {
        let text = pixel_info("$HEX $rHEX $bhex $r255 $c100 $k100 $name $r1 $g1{1} $B", [255, 128, 0], 1, 2);
        assert_eq!(text, "FF8000 FF 00 255 0 0 Dark orange 1 0.5 0");
    }
}
