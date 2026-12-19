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
const VERTICAL_TEXT_RATIO: f32 = 1.5;
const MEAN: [f32; 3] = [0.5; 3];
const STD: [f32; 3] = [0.5; 3];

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

    pub fn recognize(&mut self, image: &BgrImage, boxes: &[[Point; 4]]) -> anyhow::Result<Vec<(String, f32)>> {
        let lines: Vec<LineImage> = boxes.iter().map(line_image).collect();
        let mut results = vec![(String::new(), 0.0); boxes.len()];
        // Lines of similar width are batched together so less of each batch is padding.
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| lines[a].aspect_ratio.total_cmp(&lines[b].aspect_ratio));
        for batch in order.chunks(BATCH_SIZE) {
            self.recognize_batch(image, &lines, batch, &mut results)?;
        }
        Ok(results)
    }

    fn recognize_batch(&mut self, image: &BgrImage, lines: &[LineImage], batch: &[usize], results: &mut [(String, f32)]) -> anyhow::Result<()> {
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
            anyhow::bail!("the text recognition model returned an output of shape {shape:?}, not class scores");
        };
        let (steps, classes) = (usize::try_from(steps).unwrap_or(0), usize::try_from(classes).unwrap_or(0));
        if classes == 0 || steps.checked_mul(classes).and_then(|n| n.checked_mul(batch.len())).is_none_or(|n| n > probabilities.len()) {
            anyhow::bail!("the text recognition model returned an output of shape {shape:?}, not class scores");
        }
        for (i, &line_index) in batch.iter().enumerate() {
            let start = i * steps * classes;
            results[line_index] = decode(&self.characters, &probabilities[start..start + steps * classes], steps, classes);
        }
        Ok(())
    }
}

/// Greedy CTC decoding: take the likeliest class at each step, merge repeats, drop blanks.
fn decode(characters: &[String], probabilities: &[f32], steps: usize, classes: usize) -> (String, f32) {
    let mut text = String::new();
    let mut score_sum = 0.0f32;
    let mut score_count = 0usize;
    let mut previous = usize::MAX;
    for step in probabilities.chunks_exact(classes).take(steps) {
        let mut best = 0;
        for c in 1..classes {
            if step[c] > step[best] {
                best = c;
            }
        }
        if best != 0 && best != previous && best < characters.len() {
            text.push_str(&characters[best]);
            score_sum += step[best];
            score_count += 1;
        }
        previous = best;
    }
    (text, if score_count > 0 { score_sum / score_count as f32 } else { 0.0 })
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
