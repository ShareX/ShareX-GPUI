//! Finds text lines with a DB (differentiable binarization) model (`TextDetector.cs`). The model returns a text
//! probability for every pixel, and each connected area above the threshold becomes one rotated box.

use std::path::Path;

use anyhow::bail;
use ort::session::Session;
use ort::value::Tensor;

use crate::config::ModelConfig;
use crate::geometry::{self, Point};
use crate::tensor::{self, BgrImage};

/// Images are scaled up until their short side reaches this, and down until their long side fits the max.
const MIN_SIDE_LENGTH: usize = 64;
const MAX_SIDE_LENGTH: usize = 4000;
/// The model works on sizes that are a multiple of its downsampling stride.
const SIZE_MULTIPLE: usize = 32;
const MIN_BOX_SIZE: f32 = 3.0;

pub(crate) struct TextDetector {
    session: Session,
    params: DbParams,
}

/// The input normalization and DB post-processing values from the model's configuration.
struct DbParams {
    mean: [f32; 3],
    std: [f32; 3],
    threshold: f32,
    box_threshold: f32,
    unclip_ratio: f32,
    max_candidates: usize,
}

impl TextDetector {
    pub fn new(environment: &ort::environment::Environment, model_folder: &Path) -> anyhow::Result<Self> {
        let config = ModelConfig::load(&model_folder.join(crate::CONFIG_FILE_NAME))?;
        let session = Session::builder(environment)?.commit_from_file(crate::model_path(model_folder)?)?;
        Ok(Self {
            session,
            params: DbParams {
                mean: config.floats("mean", [0.485, 0.456, 0.406]),
                std: config.floats("std", [0.229, 0.224, 0.225]),
                threshold: config.parsed("thresh", 0.3),
                box_threshold: config.parsed("box_thresh", 0.6),
                unclip_ratio: config.parsed("unclip_ratio", 1.5),
                max_candidates: config.parsed("max_candidates", 1000),
            },
        })
    }

    /// Returns the boxes in source image coordinates, each as top-left, top-right, bottom-right, bottom-left.
    pub fn detect(&mut self, image: &BgrImage) -> anyhow::Result<Vec<[Point; 4]>> {
        let (input_width, input_height) = input_size(image.width, image.height);
        let mut input = vec![0.0f32; 3 * input_width * input_height];
        let resized = tensor::resize(image, input_width, input_height);
        tensor::fill(&mut input, 0, input_width, input_height, &resized, self.params.mean, self.params.std);
        drop(resized);

        let input = Tensor::from_array(([1usize, 3, input_height, input_width], input))?;
        let outputs = self.session.run(ort::inputs![input])?;
        let (shape, probabilities) = outputs[0].try_extract_tensor::<f32>()?;
        // A model of another kind in the models folder gives another shape: an error, not a panic.
        let &[.., map_height, map_width] = &shape[..] else {
            bail!("the text detection model returned an output of shape {shape:?}, not a probability map");
        };
        let (map_height, map_width) = (usize::try_from(map_height).unwrap_or(0), usize::try_from(map_width).unwrap_or(0));
        let Some(count) = map_width.checked_mul(map_height).filter(|&n| n > 0 && n <= probabilities.len()) else {
            bail!("the text detection model returned an output of shape {shape:?}, not a probability map");
        };
        let probabilities = &probabilities[..count];

        let scale_x = image.width as f32 / map_width as f32;
        let scale_y = image.height as f32 / map_height as f32;
        let max_x = (image.width - 1) as f32;
        let max_y = (image.height - 1) as f32;
        let mut boxes = Vec::new();
        for corners in self.params.find_boxes(probabilities, map_width, map_height) {
            let scaled = corners.map(|p| Point::new((p.x * scale_x).clamp(0.0, max_x), (p.y * scale_y).clamp(0.0, max_y)));
            if scaled[0].distance(scaled[1]) > MIN_BOX_SIZE && scaled[0].distance(scaled[3]) > MIN_BOX_SIZE {
                boxes.push(scaled);
            }
        }
        Ok(boxes)
    }
}

impl DbParams {
    fn find_boxes(&self, probabilities: &[f32], width: usize, height: usize) -> Vec<[Point; 4]> {
        let mut visited = vec![false; probabilities.len()];
        let mut pending = Vec::new();
        let mut candidates = 0;
        let mut boxes = Vec::new();
        for start in 0..probabilities.len() {
            if candidates >= self.max_candidates {
                break;
            }
            if visited[start] || probabilities[start] <= self.threshold {
                continue;
            }
            candidates += 1;
            let edge_pixels = self.collect_region(probabilities, &mut visited, &mut pending, start, width, height);
            let (corners, short_side) = geometry::min_area_rect(&geometry::convex_hull(edge_pixels));
            if short_side < MIN_BOX_SIZE || box_score(probabilities, width, height, &corners) < self.box_threshold {
                continue;
            }
            let (expanded, expanded_short_side) = geometry::unclip(corners, self.unclip_ratio);
            if expanded_short_side < MIN_BOX_SIZE + 2.0 {
                continue;
            }
            boxes.push(expanded);
        }
        boxes
    }

    /// Flood fills one 8-connected region of text pixels and returns its edge pixels, which have the same convex hull
    /// as the whole region.
    fn collect_region(&self, probabilities: &[f32], visited: &mut [bool], pending: &mut Vec<usize>, start: usize, width: usize, height: usize) -> Vec<Point> {
        let threshold = self.threshold;
        let is_text = |x: isize, y: isize| {
            x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height && probabilities[y as usize * width + x as usize] > threshold
        };
        let mut edge_pixels = Vec::new();
        visited[start] = true;
        pending.push(start);
        while let Some(index) = pending.pop() {
            let x = (index % width) as isize;
            let y = (index / width) as isize;
            if !is_text(x - 1, y) || !is_text(x + 1, y) || !is_text(x, y - 1) || !is_text(x, y + 1) {
                edge_pixels.push(Point::new(x as f32, y as f32));
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if (dx != 0 || dy != 0) && is_text(nx, ny) {
                        let neighbor = ny as usize * width + nx as usize;
                        if !visited[neighbor] {
                            visited[neighbor] = true;
                            pending.push(neighbor);
                        }
                    }
                }
            }
        }
        edge_pixels
    }
}

fn input_size(width: usize, height: usize) -> (usize, usize) {
    let mut ratio = 1.0f32;
    let short = width.min(height) as f32;
    if short < MIN_SIDE_LENGTH as f32 {
        ratio = MIN_SIDE_LENGTH as f32 / short;
    }
    let long = width.max(height) as f32;
    if long * ratio > MAX_SIDE_LENGTH as f32 {
        ratio = MAX_SIDE_LENGTH as f32 / long;
    }
    // `Math.Round` rounds halves to even.
    let round = |v: f32| (((v / SIZE_MULTIPLE as f32).round_ties_even() as usize) * SIZE_MULTIPLE).max(SIZE_MULTIPLE);
    (round(width as f32 * ratio), round(height as f32 * ratio))
}

/// The mean probability of the pixels inside the box, which filters out weak detections.
fn box_score(probabilities: &[f32], width: usize, height: usize, corners: &[Point; 4]) -> f32 {
    let bounds = geometry::bounds(corners);
    let clamp_x = |v: f32| (v as isize).clamp(0, width as isize - 1) as usize;
    let clamp_y = |v: f32| (v as isize).clamp(0, height as isize - 1) as usize;
    let (left, right) = (clamp_x(bounds.left.floor()), clamp_x(bounds.right.ceil()));
    let (top, bottom) = (clamp_y(bounds.top.floor()), clamp_y(bounds.bottom.ceil()));
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for y in top..=bottom {
        for x in left..=right {
            if is_inside(corners, x as f32, y as f32) {
                sum += probabilities[y * width + x] as f64;
                count += 1;
            }
        }
    }
    if count > 0 { (sum / count as f64) as f32 } else { 0.0 }
}

/// Whether a pixel centre is inside the convex box, counting pixels within half a pixel of an edge as a filled polygon
/// does.
fn is_inside(corners: &[Point; 4], x: f32, y: f32) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let a = corners[i];
        let edge = corners[(i + 1) % 4] - a;
        let length = edge.length();
        if length < 1e-6 {
            continue;
        }
        let distance = (edge.x * (y - a.y) - edge.y * (x - a.x)) / length;
        if distance.abs() <= 0.5 {
            continue;
        }
        let side = distance.signum();
        if sign == 0.0 {
            sign = side;
        } else if side != sign {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_rounds_to_the_stride() {
        assert_eq!(input_size(1920, 1080), (1920, 1088));
        // 80 / 32 = 2.5 rounds to even.
        assert_eq!(input_size(80, 100), (64, 96));
        // A short side under 64 is scaled up first.
        assert_eq!(input_size(320, 32), (640, 64));
        // A long side over 4000 is scaled down.
        assert_eq!(input_size(8000, 1000), (4000, 512));
    }

    #[test]
    fn box_score_averages_inside_pixels() {
        let mut map = vec![0.0f32; 10 * 10];
        for y in 2..5 {
            for x in 2..8 {
                map[y * 10 + x] = 1.0;
            }
        }
        let inside = [Point::new(2.0, 2.0), Point::new(7.0, 2.0), Point::new(7.0, 4.0), Point::new(2.0, 4.0)];
        assert_eq!(box_score(&map, 10, 10, &inside), 1.0);
        let wider = [Point::new(0.0, 2.0), Point::new(9.0, 2.0), Point::new(9.0, 4.0), Point::new(0.0, 4.0)];
        assert!((box_score(&map, 10, 10, &wider) - 0.6).abs() < 1e-6);
    }
}
