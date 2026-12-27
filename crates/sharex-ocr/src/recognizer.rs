//! Reads the text of one line image with a CTC model (`TextRecognizer.cs`). Each line is scaled to the model height and
//! the model returns a character probability for every horizontal step.

use std::path::Path;

use anyhow::bail;
use ort::session::Session;
use ort::value::Tensor;

use crate::config::ModelConfig;
use crate::geometry::Point;
use crate::tensor::{self, BgrImage};

const BATCH_SIZE: usize = 6;
const MAX_INPUT_WIDTH: usize = 3200;
/// Lines this much taller than wide are vertical text and are turned to read left to right.
pub(crate) const VERTICAL_TEXT_RATIO: f32 = 1.5;
const MEAN: [f32; 3] = [0.5; 3];
const STD: [f32; 3] = [0.5; 3];
/// Neighbouring characters are at most about a line height apart, a space between them included. A longer stretch with
/// nothing read in it, in line heights, may be a word the model has no letters for.
const UNREAD_STRETCH: f32 = 1.0;
/// A letter read with less confidence than this may be one of a script the model does not know.
const SURE_SCORE: f32 = 0.9;

/// A character read in a line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadChar {
    pub text: String,
    pub score: f32,
    /// Its distance from the start of the line, in line heights, so readings of different models can be compared.
    pub position: f32,
}

impl ReadChar {
    pub fn is_space(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// What a model reads in a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reading {
    pub chars: Vec<ReadChar>,
    /// The length of the line, in line heights.
    pub length: f32,
}

impl Reading {
    pub fn text(&self) -> String {
        self.chars.iter().map(|c| c.text.as_str()).collect()
    }

    pub fn score(&self) -> f32 {
        if self.chars.is_empty() { 0.0 } else { self.chars.iter().map(|c| c.score).sum::<f32>() / self.chars.len() as f32 }
    }

    /// Makes one space of several in a row.
    pub fn join_spaces(&mut self) {
        self.chars.dedup_by(|c, last| c.is_space() && last.is_space());
    }

    /// Whether a model of another script may read more of the line.
    pub fn may_miss_text(&self) -> bool {
        if self.chars.iter().all(ReadChar::is_space) {
            return true;
        }
        let is_unsure = |c: &ReadChar| c.score < SURE_SCORE && c.text.chars().any(char::is_alphabetic);
        let mut read = 0.0f32;
        let mut unread = 0.0f32;
        for c in self.chars.iter().filter(|c| !c.is_space()) {
            unread = unread.max(c.position - read);
            read = c.position;
        }
        unread.max(self.length - read) > UNREAD_STRETCH || self.chars.iter().any(is_unsure)
    }
}

pub(crate) struct TextRecognizer {
    session: Session,
    input_height: usize,
    min_input_width: usize,
    /// Index 0 is the CTC blank, followed by the dictionary and a space.
    characters: Vec<String>,
}

/// Where to sample a box from: its origin corner and the edges that become the line's x and y axes.
#[derive(Clone, Copy)]
struct LineImage {
    origin: Point,
    x_edge: Point,
    y_edge: Point,
    aspect_ratio: f32,
}

impl TextRecognizer {
    pub fn new(environment: &ort::environment::Environment, model_folder: &Path) -> anyhow::Result<Self> {
        let config = ModelConfig::load(&model_folder.join(crate::CONFIG_FILE_NAME))?;
        let dictionary = config.list("character_dict");
        if dictionary.is_empty() {
            bail!("{}", sharex_l10n::tr(sharex_l10n::tools::OCR_NoCharacterDictionary));
        }
        let mut characters = Vec::with_capacity(dictionary.len() + 2);
        characters.push(String::new());
        characters.extend(dictionary);
        characters.push(" ".to_owned());
        let shape = config.list("image_shape");
        // A damaged configuration in the models folder keeps the default: a height of 0 made the line crops' widths
        // `clamp(1, 0)` (a panic), and a huge one asked for more memory than there is.
        let dimension = |i: usize, default: usize| {
            let value = if shape.len() == 3 { shape[i].parse().unwrap_or(default) } else { default };
            if (1..=MAX_INPUT_WIDTH).contains(&value) { value } else { default }
        };
        let session = Session::builder(environment)?.commit_from_file(crate::model_path(model_folder)?)?;
        Ok(Self { session, input_height: dimension(1, 48), min_input_width: dimension(2, 320), characters })
    }

    pub fn recognize(&mut self, image: &BgrImage, boxes: &[[Point; 4]]) -> anyhow::Result<Vec<Reading>> {
        let lines: Vec<LineImage> = boxes.iter().map(line_image).collect();
        let mut results = vec![Reading::default(); boxes.len()];
        // Lines of similar width are batched together so less of each batch is padding.
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| lines[a].aspect_ratio.total_cmp(&lines[b].aspect_ratio));
        for batch in order.chunks(BATCH_SIZE) {
            self.recognize_batch(image, &lines, batch, &mut results)?;
        }
        Ok(results)
    }

    fn recognize_batch(&mut self, image: &BgrImage, lines: &[LineImage], batch: &[usize], results: &mut [Reading]) -> anyhow::Result<()> {
        let height = self.input_height;
        let max_aspect_ratio = batch.iter().map(|&i| lines[i].aspect_ratio).fold(self.min_input_width as f32 / height as f32, f32::max);
        let input_width = ((height as f32 * max_aspect_ratio) as usize).min(MAX_INPUT_WIDTH);
        let mut input = vec![0.0f32; batch.len() * 3 * height * input_width];
        for (i, &line_index) in batch.iter().enumerate() {
            let line = lines[line_index];
            let width = ((height as f32 * line.aspect_ratio).ceil() as usize).clamp(1, input_width);
            let crop = tensor::crop(image, line.origin, line.x_edge, line.y_edge, width, height);
            tensor::fill(&mut input, i, input_width, height, &crop, MEAN, STD);
        }
        let input = Tensor::from_array(([batch.len(), 3, height, input_width], input))?;
        let outputs = self.session.run(ort::inputs![input])?;
        let (shape, probabilities) = outputs[0].try_extract_tensor::<f32>()?;
        // A model of another kind in the models folder gives another shape: an error, not a panic.
        let &[_, steps, classes] = &shape[..] else {
            bail!("the text recognition model returned an output of shape {shape:?}, not class scores");
        };
        let (steps, classes) = (usize::try_from(steps).unwrap_or(0), usize::try_from(classes).unwrap_or(0));
        if classes == 0 || steps.checked_mul(classes).and_then(|n| n.checked_mul(batch.len())).is_none_or(|n| n > probabilities.len()) {
            bail!("the text recognition model returned an output of shape {shape:?}, not class scores");
        }
        for (i, &line_index) in batch.iter().enumerate() {
            let start = i * steps * classes;
            let steps_per_height = height as f32 * steps as f32 / input_width as f32;
            results[line_index] = Reading {
                chars: decode(&self.characters, &probabilities[start..start + steps * classes], steps, classes, steps_per_height),
                // The rest of the row is padding, up to the batch's longest line.
                length: lines[line_index].aspect_ratio.min(input_width as f32 / height as f32),
            };
        }
        Ok(())
    }
}

/// Greedy CTC decoding: take the likeliest class at each step, merge repeats, drop blanks.
fn decode(characters: &[String], probabilities: &[f32], steps: usize, classes: usize, steps_per_height: f32) -> Vec<ReadChar> {
    let mut chars = Vec::new();
    let mut previous = usize::MAX;
    for (position, step) in probabilities.chunks_exact(classes).take(steps).enumerate() {
        let mut best = 0;
        for c in 1..classes {
            if step[c] > step[best] {
                best = c;
            }
        }
        if best != 0 && best != previous && best < characters.len() {
            chars.push(ReadChar {
                text: characters[best].clone(),
                score: step[best],
                position: position as f32 / steps_per_height,
            });
        }
        previous = best;
    }
    chars
}

fn line_image(corners: &[Point; 4]) -> LineImage {
    let width = corners[0].distance(corners[1]).max(corners[3].distance(corners[2])).max(1.0);
    let height = corners[0].distance(corners[3]).max(corners[1].distance(corners[2])).max(1.0);
    if height / width >= VERTICAL_TEXT_RATIO {
        // Turned a quarter counter-clockwise: the top-right corner becomes the origin and the right edge the x axis.
        return LineImage { origin: corners[1], x_edge: corners[2] - corners[1], y_edge: corners[0] - corners[1], aspect_ratio: height / width };
    }
    LineImage { origin: corners[0], x_edge: corners[1] - corners[0], y_edge: corners[3] - corners[0], aspect_ratio: width / height }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_are_merged_and_blanks_dropped() {
        let characters = ["", "a", " "].map(str::to_owned);
        let classes = [1, 1, 0, 1, 2, 1];
        let probabilities: Vec<f32> =
            classes.iter().flat_map(|&best| (0..3).map(move |c| if c == best { 1.0 } else { 0.0 })).collect();
        let reading = Reading { chars: decode(&characters, &probabilities, 6, 3, 2.0), length: 3.0 };
        assert_eq!((reading.text().as_str(), reading.score()), ("aa a", 1.0));
        assert_eq!(reading.chars.iter().map(|c| c.position).collect::<Vec<_>>(), [0.0, 1.5, 2.0, 2.5]);
    }

    #[test]
    fn a_line_with_an_unread_stretch_may_miss_text() {
        let line = |chars: &[(&str, f32)], length: f32, score: f32| Reading {
            chars: chars.iter().map(|&(text, position)| ReadChar { text: text.into(), score, position }).collect(),
            length,
        };
        let read = [("a", 0.3), ("b", 0.8), (" ", 1.2), ("c", 1.8)];
        assert!(!line(&read, 2.0, 1.0).may_miss_text());
        assert!(line(&read, 2.0, 0.6).may_miss_text(), "not sure");
        assert!(line(&read, 5.0, 1.0).may_miss_text(), "nothing read at the end");
        assert!(line(&[("a", 0.3), (" ", 1.5), ("b", 2.5)], 3.0, 1.0).may_miss_text(), "a space is not text");
        assert!(line(&[], 2.0, 0.0).may_miss_text());
        assert!(line(&[], 1.0, 0.0).may_miss_text(), "one letter");
    }

    #[test]
    fn tall_boxes_are_read_turned() {
        let tall = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 40.0), Point::new(0.0, 40.0)];
        let line = line_image(&tall);
        assert_eq!(line.origin, Point::new(10.0, 0.0));
        assert_eq!(line.x_edge, Point::new(0.0, 40.0));
        assert_eq!(line.y_edge, Point::new(-10.0, 0.0));
        assert_eq!(line.aspect_ratio, 4.0);

        let wide = [Point::new(0.0, 0.0), Point::new(40.0, 0.0), Point::new(40.0, 10.0), Point::new(0.0, 10.0)];
        assert_eq!(line_image(&wide).aspect_ratio, 4.0);
        assert_eq!(line_image(&wide).origin, Point::new(0.0, 0.0));
    }
}
