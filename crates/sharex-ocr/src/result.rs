//! Recognized text, joined into lines and paragraphs in reading order (`OCRResult.cs`).

use crate::geometry::{self, Point, Rect};

/// Two regions are on the same line when they share at least this much of the shorter one's height.
const SAME_LINE_OVERLAP: f32 = 0.5;
/// Line spacing assumed inside a paragraph, as a share of the text height, when there are too few lines to measure it.
const DEFAULT_LINE_GAP: f32 = 0.35;
/// A gap splits a paragraph when it is at least twice the line spacing and wider by at least this share of the text
/// height.
const PARAGRAPH_GAP_MARGIN: f32 = 0.35;
/// Lines whose text heights differ this much, such as a heading and the text under it, are in different paragraphs.
const PARAGRAPH_HEIGHT_RATIO: f32 = 1.6;

/// One detected piece of text. Points are the corners of its box in image pixels: top-left, top-right, bottom-right,
/// bottom-left.
#[derive(Clone, Debug, PartialEq)]
pub struct OcrTextRegion {
    pub points: [Point; 4],
    pub text: String,
    pub score: f32,
    pub bounds: Rect,
}

impl OcrTextRegion {
    pub fn new(points: [Point; 4], text: String, score: f32) -> Self {
        Self { bounds: geometry::bounds(&points), points, text, score }
    }
}

/// Regions that sit side by side, joined in reading order. `height` is the typical text height of the line.
/// `starts_paragraph` is true when the line is set apart from the one above it, so it begins a new block of text.
#[derive(Clone, Debug, PartialEq)]
pub struct OcrTextLine {
    pub text: String,
    pub bounds: Rect,
    pub height: f32,
    pub starts_paragraph: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OcrResult {
    pub regions: Vec<OcrTextRegion>,
    pub lines: Vec<OcrTextLine>,
    /// Text may be left out or misread: a line has a stretch the models at hand could not read. It can be a script
    /// whose model is not installed, but icons and noise look the same.
    pub may_miss_text: bool,
}

impl OcrResult {
    pub fn new(regions: Vec<OcrTextRegion>) -> Self {
        let lines = group_lines(&regions);
        Self { regions, lines, may_miss_text: false }
    }

    /// Lines are joined with `new_line`, and with an empty line between paragraphs when `separate_paragraphs` is set;
    /// a single line joins them with spaces.
    pub fn text(&self, single_line: bool, separate_paragraphs: bool, new_line: &str) -> String {
        if single_line {
            return self.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join(" ");
        }
        let mut text = String::new();
        for line in &self.lines {
            if !text.is_empty() {
                text.push_str(new_line);
                if separate_paragraphs && line.starts_paragraph {
                    text.push_str(new_line);
                }
            }
            text.push_str(&line.text);
        }
        text
    }
}

/// Joins regions that sit side by side into lines, read top to bottom and left to right.
fn group_lines(regions: &[OcrTextRegion]) -> Vec<OcrTextLine> {
    let mut sorted: Vec<&OcrTextRegion> = regions.iter().collect();
    sorted.sort_by(|a, b| a.bounds.mid_y().total_cmp(&b.bounds.mid_y()));
    let mut groups: Vec<Vec<&OcrTextRegion>> = Vec::new();
    for region in sorted {
        match groups.last_mut() {
            Some(group) if is_same_line(group, region) => group.push(region),
            _ => groups.push(vec![region]),
        }
    }
    let lines = groups.into_iter().map(create_line).collect();
    mark_paragraphs(lines)
}

fn create_line(mut group: Vec<&OcrTextRegion>) -> OcrTextLine {
    group.sort_by(|a, b| a.bounds.left.total_cmp(&b.bounds.left));
    let text = group.iter().map(|region| region.text.as_str()).collect::<Vec<_>>().join(" ");
    let bounds = group.iter().fold(group[0].bounds, |bounds, region| bounds.union(&region.bounds));
    // The median keeps one tall or short box, such as a symbol, from deciding the height of the whole line.
    let height = median(group.iter().map(|region| region.bounds.height()).collect());
    OcrTextLine { text, bounds, height, starts_paragraph: false }
}

fn is_same_line(line: &[&OcrTextRegion], region: &OcrTextRegion) -> bool {
    let top = line.iter().map(|item| item.bounds.top).fold(f32::MAX, f32::min);
    let bottom = line.iter().map(|item| item.bounds.bottom).fold(f32::MIN, f32::max);
    let overlap = bottom.min(region.bounds.bottom) - top.max(region.bounds.top);
    let height = (bottom - top).min(region.bounds.height());
    height > 0.0 && overlap >= height * SAME_LINE_OVERLAP
}

/// Decides where paragraphs begin. Text is set in blocks whose lines are evenly spaced, so the usual line spacing is
/// measured from the image and a line starts a paragraph when it is clearly further from the line above than that. A
/// change of text size, such as after a heading, or a line that does not sit under the one above it at all, such as
/// text in another part of the screen, starts a paragraph too.
fn mark_paragraphs(mut lines: Vec<OcrTextLine>) -> Vec<OcrTextLine> {
    if lines.len() < 2 {
        return lines;
    }
    let line_gap = line_gap(&lines);
    for i in 1..lines.len() {
        let (previous, line) = (&lines[i - 1], &lines[i]);
        let height = previous.height.min(line.height);
        let starts = height > 0.0
            && (gap(previous, line) / height > (line_gap * 2.0).max(line_gap + PARAGRAPH_GAP_MARGIN)
                || previous.height.max(line.height) / height >= PARAGRAPH_HEIGHT_RATIO
                || !overlaps_horizontally(previous, line));
        lines[i].starts_paragraph = starts;
    }
    lines
}

/// The line spacing inside paragraphs, as a share of the text height. Most gaps between lines are inside a paragraph,
/// and the gaps between paragraphs are the wide ones, so a low percentile of the gaps is the spacing. Only pairs of
/// lines that could be in one paragraph, under each other and of a similar size, are measured.
fn line_gap(lines: &[OcrTextLine]) -> f32 {
    let mut gaps: Vec<f32> = lines
        .windows(2)
        .filter_map(|pair| {
            let (previous, line) = (&pair[0], &pair[1]);
            let height = previous.height.min(line.height);
            (height > 0.0 && previous.height.max(line.height) / height < PARAGRAPH_HEIGHT_RATIO && overlaps_horizontally(previous, line))
                .then(|| gap(previous, line).max(0.0) / height)
        })
        .collect();
    if gaps.len() < 2 {
        return DEFAULT_LINE_GAP;
    }
    gaps.sort_by(f32::total_cmp);
    gaps[(gaps.len() - 1) / 4]
}

fn gap(upper: &OcrTextLine, lower: &OcrTextLine) -> f32 {
    lower.bounds.top - upper.bounds.bottom
}

fn overlaps_horizontally(a: &OcrTextLine, b: &OcrTextLine) -> bool {
    a.bounds.right.min(b.bounds.right) > a.bounds.left.max(b.bounds.left)
}

fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 { values[middle] } else { (values[middle - 1] + values[middle]) / 2.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(left: f32, top: f32, right: f32, bottom: f32, text: &str) -> OcrTextRegion {
        let points = [Point::new(left, top), Point::new(right, top), Point::new(right, bottom), Point::new(left, bottom)];
        OcrTextRegion::new(points, text.to_owned(), 0.9)
    }

    #[test]
    fn regions_side_by_side_form_one_line_in_reading_order() {
        let result = OcrResult::new(vec![region(120.0, 12.0, 200.0, 30.0, "world"), region(10.0, 10.0, 100.0, 30.0, "Hello")]);
        assert_eq!(result.lines.len(), 1);
        assert_eq!(result.text(false, true, "\n"), "Hello world");
    }

    #[test]
    fn evenly_spaced_lines_are_one_paragraph_and_a_wide_gap_starts_another() {
        let result = OcrResult::new(vec![
            region(10.0, 0.0, 300.0, 20.0, "one"),
            region(10.0, 28.0, 300.0, 48.0, "two"),
            region(10.0, 56.0, 300.0, 76.0, "three"),
            region(10.0, 140.0, 300.0, 160.0, "four"),
            region(10.0, 168.0, 300.0, 188.0, "five"),
        ]);
        assert_eq!(result.text(false, true, "\n"), "one\ntwo\nthree\n\nfour\nfive");
        assert_eq!(result.text(false, false, "\r\n"), "one\r\ntwo\r\nthree\r\nfour\r\nfive");
        assert_eq!(result.text(true, true, "\n"), "one two three four five");
    }

    #[test]
    fn a_heading_and_text_elsewhere_start_paragraphs() {
        let result = OcrResult::new(vec![
            region(10.0, 0.0, 300.0, 40.0, "Heading"),
            region(10.0, 48.0, 300.0, 64.0, "body"),
            region(10.0, 70.0, 300.0, 86.0, "more"),
            region(600.0, 92.0, 800.0, 108.0, "aside"),
        ]);
        let starts: Vec<bool> = result.lines.iter().map(|line| line.starts_paragraph).collect();
        assert_eq!(starts, [false, true, false, true]);
    }

    #[test]
    fn no_regions_give_no_text() {
        assert_eq!(OcrResult::new(Vec::new()).text(false, true, "\n"), "");
    }
}
