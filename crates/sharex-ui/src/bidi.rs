//! Right-to-left text that wraps (#1291).
//!
//! GPUI wraps a shaped line by where its glyphs sit from the left (`compute_wrap_boundaries` walks them in visual
//! order). Right-to-left text is in visual order once laid out (GPUI's text systems do that),
//! so GPUI would put the end of an Arabic sentence on its first line. The Unicode Bidirectional Algorithm (UAX #9) and
//! Avalonia's `TextLayout` break a paragraph in logical order and then put each line in visual order on its own.
//!
//! [`break_lines`] does the breaking: it turns the spaces where a right-to-left paragraph breaks into line feeds, so
//! GPUI lays out each line by itself, as one line, and each reads in the right order. A space and a line feed are one
//! byte each, so every byte keeps its index: highlights, selections and hit tests that count bytes in the text still
//! count them right. [`crate::line_text::LineText`] uses it, and [`crate::line_text::wrapping`] gives wrapped labels.
//! Text without right-to-left letters keeps GPUI's own wrapping.

use std::ops::Range;
use unicode_bidi::{BidiClass, bidi_class};

/// Whether `text` has text that resolves to a right-to-left level in a left-to-right paragraph: Hebrew, Arabic, Persian
/// and the like, or a right-to-left embedding, override or isolate. Text without it (most) is left as it is.
pub fn has_right_to_left(text: &str) -> bool {
    text.chars().any(|c| {
        c >= '\u{0590}'
            && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI)
    })
}

/// `text` with the spaces where its lines break in logical order turned into line feeds, for lines no wider than
/// `width` by `measure` (the width of the bytes in a range, shaped as one line); `None` when no paragraph (a piece
/// between line feeds) has right-to-left text, so GPUI wraps it as it does. Each such paragraph breaks greedily at
/// spaces, as Avalonia's `TextLayout` does: a line takes the most words that fit, not counting the space it breaks
/// at, and a word wider than `width` keeps a line to itself (GPUI then wraps that line as it can). A paragraph that
/// fits as a whole, spaces at its end included (GPUI counts them), is left as it is.
pub fn break_lines(text: &str, width: f32, mut measure: impl FnMut(Range<usize>) -> f32) -> Option<String> {
    if !has_right_to_left(text) {
        return None;
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut paragraph_start = 0;
    for paragraph in text.split('\n') {
        let paragraph_end = paragraph_start + paragraph.len();
        if has_right_to_left(paragraph) && measure(paragraph_start..paragraph_end) > width {
            let spaces = paragraph.match_indices(' ').map(|(i, _)| paragraph_start + i);
            let mut line_start = paragraph_start;
            // Where the longest line that fits so far ends (at a space).
            let mut fits: Option<usize> = None;
            for end in spaces.chain(std::iter::once(paragraph_end)) {
                if end <= line_start || measure(line_start..end) <= width {
                    fits = Some(end);
                    continue;
                }
                if let Some(at) = fits.take().filter(|&at| at > line_start) {
                    bytes[at] = b'\n';
                    line_start = at + 1;
                    if measure(line_start..end) <= width {
                        fits = Some(end);
                        continue;
                    }
                }
                // One word wider than the line: it ends its own line.
                if end < paragraph_end {
                    bytes[end] = b'\n';
                    line_start = end + 1;
                }
            }
        }
        paragraph_start = paragraph_end + 1;
    }
    // Only ASCII spaces became ASCII line feeds.
    Some(String::from_utf8(bytes).expect("still UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_to_left_text_is_found() {
        assert!(!has_right_to_left("Application settings"));
        assert!(!has_right_to_left("Größe 123 ٣"), "Arabic-Indic digits alone stay left to right");
        assert!(has_right_to_left("إعدادات"));
        assert!(has_right_to_left("שלום"));
        assert!(has_right_to_left("a\u{202B}b\u{202C}"));
    }

    /// One unit a character.
    fn wrap(text: &str, width: f32) -> Option<String> {
        break_lines(text, width, |range| text[range].chars().count() as f32)
    }

    #[test]
    fn left_to_right_text_is_left_to_gpui() {
        assert!(!has_right_to_left("Application settings"));
        assert!(!has_right_to_left("Größe 123 ٣"), "Arabic-Indic digits alone stay left to right");
        assert!(!has_right_to_left("\u{65E5}\u{672C}\u{8A9E}"));
        assert!(has_right_to_left("إعدادات"));
        assert!(has_right_to_left("שלום"));
        assert!(has_right_to_left("a\u{202B}b\u{202C}"));
        assert_eq!(wrap("aa bb cc", 5.0), None);
    }

    #[test]
    fn right_to_left_paragraphs_break_in_reading_order() {
        // "ابب" is three units, like "aaa".
        let (a, b, c) = ("اا", "بب", "تت");
        assert_eq!(wrap(&format!("{a} {b} {c}"), 8.0).unwrap(), format!("{a} {b} {c}"));
        assert_eq!(wrap(&format!("{a} {b} {c}"), 5.0).unwrap(), format!("{a} {b}\n{c}"));
        assert_eq!(wrap(&format!("{a} {b} {c}"), 2.0).unwrap(), format!("{a}\n{b}\n{c}"));
        // The space a line breaks at doesn't count: "اا بب" is exactly 5.
        assert_eq!(wrap(&format!("{a} {b} {c}"), 4.9).unwrap(), format!("{a}\n{b}\n{c}"));
        // A word wider than the line keeps a line to itself, wherever it is.
        assert_eq!(wrap(&format!("ااااااا {b} {c}"), 5.0).unwrap(), format!("ااااااا\n{b} {c}"));
        assert_eq!(wrap(&format!("{b} ااااااا {c}"), 5.0).unwrap(), format!("{b}\nااااااا\n{c}"));
        assert_eq!(wrap(&format!("{b} {c} ااااااا"), 5.0).unwrap(), format!("{b} {c}\nااااااا"));
        assert_eq!(wrap("", 5.0), None);
    }

    #[test]
    fn every_byte_keeps_its_index() {
        let text = "ShareX را باز کنید...\nEnglish line that is long\nشلام עולם";
        let wrapped = wrap(text, 6.0).unwrap();
        assert_eq!(wrapped.len(), text.len());
        for (a, b) in text.bytes().zip(wrapped.bytes()) {
            assert!(a == b || (a == b' ' && b == b'\n'), "{a} {b}");
        }
        // The paragraph without right-to-left text is left to GPUI's wrapping.
        assert!(wrapped.contains("\nEnglish line that is long\n"));
        assert_eq!(wrapped.split('\n').next_back().unwrap(), "עולם");
    }

    /// Persian joins parts of one word with a zero width non-joiner ("به‌صورت"); a line never breaks there, only at
    /// spaces, so the word stays whole (D137).
    #[test]
    fn a_zero_width_non_joiner_is_not_a_break() {
        let text = "نتایج به\u{200C}صورت تصویر";
        // "نتایج" is 5 units, "به‌صورت" 7, "تصویر" 5.
        assert_eq!(wrap(text, 9.0).unwrap(), "نتایج\nبه\u{200C}صورت\nتصویر");
        assert_eq!(wrap(text, 13.0).unwrap(), "نتایج به\u{200C}صورت\nتصویر");
    }

    /// A paragraph that fits is measured once and left as it is. Spaces at its end count, as GPUI counts them when it
    /// wraps: words that fit only without them break before them, so GPUI never wraps the words itself.
    #[test]
    fn a_paragraph_that_fits_stays_one_line() {
        let text = "اا بب\nتت";
        let mut measured = 0;
        let wrapped = break_lines(text, 5.0, |range| {
            measured += 1;
            text[range].chars().count() as f32
        });
        assert_eq!(wrapped.unwrap(), text);
        assert_eq!(measured, 2, "each paragraph once");
        assert_eq!(wrap("اا بب  ", 5.0).unwrap(), "اا بب\n ");
    }

    #[test]
    fn spaces_in_a_row_stay_valid() {
        let text = "اا  بب   تت ";
        let wrapped = wrap(text, 3.0).unwrap();
        assert_eq!(wrapped.len(), text.len());
        assert!(wrapped.split('\n').all(|line| line.trim().chars().count() <= 3 || !line.trim().contains(' ')), "{wrapped:?}");
    }
}
