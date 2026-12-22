//! Right-to-left text in a line GPUI's Linux text system lays out (#1294).
//!
//! GPUI's text system there (cosmic-text) takes each paragraph's direction from its first strong character (UAX #9 rules
//! P2 and P3), so an all-Arabic caption is a right-to-left paragraph and its
//! trailing "..." lands on the left. [`with_left_to_right_paragraphs`] puts a left-to-right mark at the start
//! of each paragraph of such text before it is shaped, and [`without_marks`] takes the marks' glyphs out of the layout
//! after, so Linux lays it out as Windows and C# do.

use crate::bidi::has_right_to_left;
use gpui::{FontRun, LineLayout, ShapedGlyph, ShapedGlyphs, ShapedRun};
use unicode_bidi::{BidiClass, bidi_class};

/// U+200E LEFT-TO-RIGHT MARK: a strong left-to-right character with no glyph and no advance.
const LRM: &str = "\u{200E}";

/// `text` with a left-to-right mark at the start of each paragraph (the text, and the text after each paragraph
/// separator, bidi class B) that isn't empty, and the bytes of `text` the marks go before, in order; `None` when `text`
/// has no right-to-left text, whose paragraphs are left to right as they are. cosmic-text then takes every paragraph
/// as left to right, as DirectWrite's left-to-right reading direction and Avalonia's `FlowDirection.LeftToRight` do.
pub fn with_left_to_right_paragraphs(text: &str) -> Option<(String, Vec<usize>)> {
    if !has_right_to_left(text) {
        return None;
    }
    let mut marked = String::with_capacity(text.len() + LRM.len());
    let mut marks = Vec::new();
    let mut paragraph_start = true;
    for (i, c) in text.char_indices() {
        let separator = bidi_class(c) == BidiClass::B;
        if paragraph_start && !separator {
            marked.push_str(LRM);
            marks.push(i);
            paragraph_start = false;
        }
        marked.push(c);
        paragraph_start |= separator;
    }
    Some((marked, marks))
}

/// `runs` (font runs over a text) over the text [`with_left_to_right_paragraphs`] made of it, the marks before the
/// bytes `marks`: each mark is shaped in the font of the character it stands before.
pub fn runs_with_marks(runs: &[FontRun], marks: &[usize]) -> Vec<FontRun> {
    let mut start = 0;
    runs.iter()
        .map(|run| {
            let end = start + run.len;
            let inside = marks.iter().filter(|&&m| m >= start && m < end).count();
            start = end;
            FontRun { len: run.len + inside * LRM.len(), font_id: run.font_id }
        })
        .collect()
}

/// `layout`, of the text [`with_left_to_right_paragraphs`] made of `text` (the marks before its bytes `marks`), as a
/// layout of `text`: the marks' glyphs dropped and every other glyph's index moved back to its byte in `text`. A mark
/// has no advance, so nothing else moves.
pub fn without_marks(text: &str, marks: &[usize], layout: LineLayout) -> LineLayout {
    // Where each mark starts in the marked text.
    let starts: Vec<usize> = marks.iter().enumerate().map(|(n, &m)| m + n * LRM.len()).collect();
    let runs = layout
        .runs
        .into_iter()
        .filter_map(|run| {
            let glyphs: Vec<ShapedGlyph> = run
                .glyphs
                .into_iter()
                .filter_map(|glyph| {
                    // The marks at or before the glyph's byte; the glyph is a mark's if its byte is in the last.
                    let before = starts.partition_point(|&s| s <= glyph.index);
                    if before > 0 && glyph.index < starts[before - 1] + LRM.len() {
                        return None;
                    }
                    Some(ShapedGlyph { index: glyph.index - before * LRM.len(), ..glyph })
                })
                .collect();
            (!glyphs.is_empty()).then_some(ShapedRun { font_id: run.font_id, glyphs: ShapedGlyphs::from_vec(glyphs) })
        })
        .collect();
    LineLayout { runs, len: text.len(), ..layout }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontId, GlyphId, point, px};

    const FONT: FontId = FontId(0);

    /// `(index, x, y)` of each glyph in the order the layout paints them.
    fn placed(layout: &LineLayout) -> Vec<(usize, f32, f32)> {
        layout
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .map(|g| (g.index, (f32::from(g.position.x) * 100.0).round() / 100.0, f32::from(g.position.y)))
            .collect()
    }

    #[test]
    fn marks_go_before_each_paragraph_of_right_to_left_text() {
        assert_eq!(with_left_to_right_paragraphs("Application settings..."), None);
        let (marked, marks) = with_left_to_right_paragraphs("إعدادات...").unwrap();
        assert_eq!(marked, "\u{200E}إعدادات...");
        assert_eq!(marks, [0]);
        // After each paragraph separator too, but not after a line separator, between two separators or at the end.
        let text = "a\rب\u{2029}\u{2029}ت\u{2028}ث\r";
        let (marked, marks) = with_left_to_right_paragraphs(text).unwrap();
        assert_eq!(marked, "\u{200E}a\r\u{200E}ب\u{2029}\u{2029}\u{200E}ت\u{2028}ث\r");
        assert_eq!(marks, [0, 2, 10]);
        let runs = [FontRun { len: 2, font_id: FONT }, FontRun { len: text.len() - 2, font_id: FontId(1) }];
        let runs = runs_with_marks(&runs, &marks);
        assert_eq!(runs.iter().map(|r| r.len).collect::<Vec<_>>(), [2 + 3, text.len() - 2 + 6]);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), marked.len());
    }

    /// cosmic-text gives a mark a glyph with no advance at its byte: it goes, and the other glyphs keep their places,
    /// at their bytes in the text without marks.
    #[test]
    fn the_marks_glyphs_are_taken_out() {
        let text = "ب...\rت";
        let (_, marks) = with_left_to_right_paragraphs(text).unwrap();
        assert_eq!(marks, [0, 6]);
        // Marked: LRM 0..3, ب 3..5, "..." 5..8, \r 8, LRM 9..12, ت 12..14.
        let glyph = |index, x| ShapedGlyph { id: GlyphId(1), position: point(px(x), px(0.0)), index, is_emoji: false };
        let marked = LineLayout {
            font_size: px(20.0),
            width: px(40.0),
            ascent: px(18.0),
            descent: px(5.0),
            runs: vec![
                ShapedRun {
                    font_id: FONT,
                    glyphs: ShapedGlyphs::from_vec(vec![glyph(0, 0.0), glyph(3, 0.0), glyph(5, 8.0), glyph(6, 12.0), glyph(7, 16.0), glyph(8, 20.0)]),
                },
                ShapedRun { font_id: FontId(1), glyphs: ShapedGlyphs::from_vec(vec![glyph(9, 20.0)]) },
                ShapedRun { font_id: FONT, glyphs: ShapedGlyphs::from_vec(vec![glyph(12, 25.0)]) },
            ],
            len: text.len() + 6,
        };
        let layout = without_marks(text, &marks, marked);
        assert_eq!(layout.len, text.len());
        assert_eq!(layout.runs.len(), 2, "a run of marks alone goes");
        assert_eq!(
            placed(&layout),
            vec![(0, 0.0, 0.0), (2, 8.0, 0.0), (3, 12.0, 0.0), (4, 16.0, 0.0), (5, 20.0, 0.0), (6, 25.0, 0.0)]
        );
    }
}
