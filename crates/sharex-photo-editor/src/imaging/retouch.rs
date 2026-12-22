//! The retouching algorithms (`Imaging/Retouch.cs`): Poisson blending for the healing brush, the patch tool and
//! content-aware move; the live wire behind the magnetic lasso and the magnetic pen; and the automatic selections
//! (Object Selection, Select Subject, Quick Selection) and red-eye removal.

use tiny_skia::Pixmap;

use crate::color;
use crate::geometry::{Point, PointI, Rect, RectI};
use crate::imaging::color_math::{self as cm, clamp, max_nan};
use crate::imaging::dotnet_random::DotnetRandom;
use crate::imaging::{filter_ops, mask_ops, par_chunks_mut};
use crate::surface::Mask;

#[inline]
fn pixel(p: &Pixmap, x: i32, y: i32) -> u32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::load(&p.data()[i..i + 4])
}

#[inline]
fn set_pixel(p: &mut Pixmap, x: i32, y: i32, v: u32) {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::store(&mut p.data_mut()[i..i + 4], v);
}

/// `PoissonBlend.Blend`: blends `source` into `target` inside the mask, so that the source's texture is kept while
/// its colour and lighting meet the target along the mask's edge. `target`, `source` and `mask` are the same size;
/// `limit` narrows the area worked on.
pub fn poisson_blend(target: &mut Pixmap, source: &Pixmap, mask: &Mask, limit: Option<RectI>) {
    let mut bounds = mask.bounds();
    if let Some(l) = limit {
        bounds.intersect(l);
    }
    bounds.inflate(2, 2);
    bounds.intersect(RectI::new(0, 0, target.width() as i32, target.height() as i32));
    if bounds.is_empty() {
        return;
    }
    let (w, h) = (bounds.width(), bounds.height());
    let n = (w * h) as usize;
    let mut diff = [vec![0f32; n], vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    let mut inside = vec![false; n];
    for y in 0..h {
        for x in 0..w {
            let (bx, by) = (x + bounds.left, y + bounds.top);
            let i = (y * w + x) as usize;
            inside[i] = mask.get(bx, by) > 0 && x > 0 && y > 0 && x < w - 1 && y < h - 1;
            let (t, s) = (pixel(target, bx, by), pixel(source, bx, by));
            for (c, shift) in [24, 16, 8, 0].into_iter().enumerate() {
                diff[c][i] = ((t >> shift) & 0xFF) as f32 - ((s >> shift) & 0xFF) as f32;
            }
        }
    }

    // Solve the Laplace equation for the difference with the edge as fixed values (membrane interpolation).
    for d in &mut diff {
        for (v, &inside) in d.iter_mut().zip(&inside) {
            if inside {
                *v = 0.0;
            }
        }
        solve_laplace(d, &inside, w, h);
    }

    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let (bx, by) = (x + bounds.left, y + bounds.top);
            let coverage = mask.get(bx, by);
            if coverage == 0 {
                continue;
            }
            let s = pixel(source, bx, by);
            let a = (s >> 24) as f32 + diff[0][i];
            let r = ((s >> 16) & 0xFF) as f32 + diff[1][i];
            let g = ((s >> 8) & 0xFF) as f32 + diff[2][i];
            let b = (s & 0xFF) as f32 + diff[3][i];
            let a8 = ((a + 0.5) as i32).clamp(0, 255);
            let ch = |v: f32| ((v + 0.5) as i32).clamp(0, a8) as u32;
            let healed = ((a8 as u32) << 24) | (ch(r) << 16) | (ch(g) << 8) | ch(b);
            let v = if coverage == 255 { healed } else { cm::lerp_premul(pixel(target, bx, by), healed, coverage as f32 / 255.0) };
            set_pixel(target, bx, by, v);
        }
    }
}

/// `PoissonBlend.SolveLaplace`: successive over-relaxation inside the cells marked `inside`, started from a half
/// size solution when the area is over 48 pixels each way. Cells next to an inside cell must be inside the grid.
pub fn solve_laplace(values: &mut [f32], inside: &[bool], w: i32, h: i32) {
    if w > 48 && h > 48 {
        // Solve a half resolution problem first to get a good initial guess.
        let (cw, ch) = ((w + 1) / 2, (h + 1) / 2);
        let mut coarse = vec![0f32; (cw * ch) as usize];
        let mut coarse_inside = vec![false; (cw * ch) as usize];
        for y in 0..ch {
            for x in 0..cw {
                let (mut sum, mut count, mut all_inside) = (0f32, 0, true);
                for dy in 0..2 {
                    for dx in 0..2 {
                        let fi = ((y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)) as usize;
                        if inside[fi] {
                            continue;
                        }
                        all_inside = false;
                        sum += values[fi];
                        count += 1;
                    }
                }
                coarse_inside[(y * cw + x) as usize] = all_inside && x > 0 && y > 0 && x < cw - 1 && y < ch - 1;
                coarse[(y * cw + x) as usize] = if count > 0 { sum / count as f32 } else { 0.0 };
            }
        }
        solve_laplace(&mut coarse, &coarse_inside, cw, ch);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if inside[i] {
                    values[i] = coarse[((y / 2).min(ch - 1) * cw + (x / 2).min(cw - 1)) as usize];
                }
            }
        }
    }

    let cells: Vec<usize> = (0..inside.len()).filter(|&i| inside[i]).collect();
    const OMEGA: f32 = 1.85;
    let iterations = w.max(h).clamp(30, 300);
    let w = w as usize;
    for _ in 0..iterations {
        let mut max_change = 0f32;
        for &i in &cells {
            let avg = (values[i - 1] + values[i + 1] + values[i - w] + values[i + w]) * 0.25;
            let change = OMEGA * (avg - values[i]);
            values[i] += change;
            if change.abs() > max_change {
                max_change = change.abs();
            }
        }
        if max_change < 0.05 {
            break;
        }
    }
}

/// .NET's `PriorityQueue<int, float>`: a four-way min-heap. Equal priorities come out in its order, which decides
/// between equally short paths. The priorities are path lengths, never NaN.
struct DotnetPriorityQueue {
    nodes: Vec<(usize, f32)>,
}

impl DotnetPriorityQueue {
    fn enqueue(&mut self, element: usize, priority: f32) {
        let mut index = self.nodes.len();
        self.nodes.push((element, priority));
        while index > 0 {
            let parent = (index - 1) >> 2;
            if priority < self.nodes[parent].1 {
                self.nodes[index] = self.nodes[parent];
                index = parent;
            } else {
                break;
            }
        }
        self.nodes[index] = (element, priority);
    }

    fn dequeue(&mut self) -> Option<(usize, f32)> {
        let root = *self.nodes.first()?;
        let last = self.nodes.pop().unwrap();
        let size = self.nodes.len();
        if size > 0 {
            let mut index = 0;
            loop {
                let mut i = (index << 2) + 1;
                if i >= size {
                    break;
                }
                let (mut min_child, mut min_index) = (self.nodes[i], i);
                let upper = (i + 4).min(size);
                i += 1;
                while i < upper {
                    if self.nodes[i].1 < min_child.1 {
                        (min_child, min_index) = (self.nodes[i], i);
                    }
                    i += 1;
                }
                if last.1 <= min_child.1 {
                    break;
                }
                self.nodes[index] = min_child;
                index = min_index;
            }
            self.nodes[index] = last;
        }
        Some(root)
    }
}

/// Intelligent scissors for the magnetic lasso and the magnetic pen (`LiveWire`).
pub struct LiveWire {
    width: i32,
    height: i32,
    cost: Vec<f32>,
    gradient: Vec<f32>,
}

impl LiveWire {
    /// The live wire over an image's edges: a Sobel gradient of its luminance after a 1.5 px Gaussian blur.
    pub fn new(image: &Pixmap) -> LiveWire {
        let (width, height) = (image.width() as i32, image.height() as i32);
        let gradient = compute_gradient(image, width, height);
        // `Enumerable.Max`: NaN only when every value is NaN.
        let max = gradient.iter().copied().reduce(|a, b| if b > a || a.is_nan() { b } else { a }).unwrap_or(0.0);
        let max = max_nan(1e-3, max);
        let cost = gradient.iter().map(|&g| 1.0 - g / max + 0.02).collect();
        LiveWire { width, height, cost, gradient }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// The edge strength at a pixel, 0 outside (`GradientAt`).
    pub fn gradient_at(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x >= self.width || y >= self.height { 0.0 } else { self.gradient[(y * self.width + x) as usize] }
    }

    /// Moves a point to the strongest edge within a radius (`Snap`).
    pub fn snap(&self, point: PointI, radius: i32) -> PointI {
        let mut best = point;
        let mut best_value = self.gradient_at(point.x, point.y);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                let v = self.gradient_at(point.x + dx, point.y + dy) - (dx * dx + dy * dy) as f32 * 0.0005;
                if v > best_value {
                    best_value = v;
                    best = PointI::new(point.x + dx, point.y + dy);
                }
            }
        }
        best
    }

    /// The cheapest path between two points along the edges, by Dijkstra's algorithm in a window `margin` pixels
    /// around them (`FindPath`; C#'s default margin is 24).
    pub fn find_path(&self, start: PointI, end: PointI, margin: i32) -> Vec<PointI> {
        let (start, end) = (self.clamp(start), self.clamp(end));
        let mut window = RectI::new(
            start.x.min(end.x) - margin,
            start.y.min(end.y) - margin,
            start.x.max(end.x) + margin + 1,
            start.y.max(end.y) + margin + 1,
        );
        window.intersect(RectI::new(0, 0, self.width, self.height));
        let (w, h) = (window.width(), window.height());
        let mut dist = vec![f32::MAX; (w * h) as usize];
        let mut previous = vec![-1i32; (w * h) as usize];
        let index = |p: PointI| ((p.y - window.top) * w + (p.x - window.left)) as usize;
        let (start_index, end_index) = (index(start), index(end));
        let mut queue = DotnetPriorityQueue { nodes: Vec::new() };
        dist[start_index] = 0.0;
        queue.enqueue(start_index, 0.0);
        while let Some((current, d)) = queue.dequeue() {
            if d > dist[current] {
                continue;
            }
            if current == end_index {
                break;
            }
            let (cx, cy) = (current as i32 % w, current as i32 / w);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let (nx, ny) = (cx + dx, cy + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let ni = (ny * w + nx) as usize;
                    // C# writes 1.4142, not the square root of two.
                    #[allow(clippy::approx_constant)]
                    let diagonal = 1.4142f32;
                    let step = if dx != 0 && dy != 0 { diagonal } else { 1.0 } * self.cost[((ny + window.top) * self.width + nx + window.left) as usize];
                    let nd = d + step;
                    if nd < dist[ni] {
                        dist[ni] = nd;
                        previous[ni] = current as i32;
                        queue.enqueue(ni, nd);
                    }
                }
            }
        }
        let mut path = Vec::new();
        let mut i = end_index as i32;
        while i >= 0 {
            path.push(PointI::new(i % w + window.left, i / w + window.top));
            if i as usize == start_index {
                break;
            }
            i = previous[i as usize];
        }
        path.reverse();
        path
    }

    fn clamp(&self, p: PointI) -> PointI {
        PointI::new(p.x.clamp(0, self.width - 1), p.y.clamp(0, self.height - 1))
    }
}

/// `LiveWire.ComputeGradient`.
fn compute_gradient(image: &Pixmap, width: i32, height: i32) -> Vec<f32> {
    let smooth = filter_ops::gaussian_blur(image, 1.5);
    let lum: Vec<f32> = smooth
        .data()
        .chunks_exact(4)
        .map(|px| {
            let (r, g, b, a) = cm::unpack(color::load(px));
            cm::luminance(r, g, b) * a
        })
        .collect();
    let l = |x: i32, y: i32| lum[(y.clamp(0, height - 1) * width + x.clamp(0, width - 1)) as usize];
    let mut gradient = vec![0f32; (width * height) as usize];
    par_chunks_mut(&mut gradient, width as usize, |start, row| {
        let y = (start / width as usize) as i32;
        for (x, g) in row.iter_mut().enumerate() {
            let x = x as i32;
            let gx = l(x + 1, y - 1) + 2.0 * l(x + 1, y) + l(x + 1, y + 1) - l(x - 1, y - 1) - 2.0 * l(x - 1, y) - l(x - 1, y + 1);
            let gy = l(x - 1, y + 1) + 2.0 * l(x, y + 1) + l(x + 1, y + 1) - l(x - 1, y - 1) - 2.0 * l(x, y - 1) - l(x + 1, y - 1);
            *g = (gx * gx + gy * gy).sqrt();
        }
    });
    gradient
}

/// A colour in 0..255 per channel (`SmartSelection.Rgb`).
#[derive(Clone, Copy, Debug)]
struct Rgb {
    r: f32,
    g: f32,
    b: f32,
}

impl Rgb {
    fn dist(self, o: Rgb) -> f32 {
        (self.r - o.r) * (self.r - o.r) + (self.g - o.g) * (self.g - o.g) + (self.b - o.b) * (self.b - o.b)
    }
}

/// `ReadColors`: every pixel over white, so transparent pixels look like background.
fn read_colors(image: &Pixmap) -> Vec<Rgb> {
    image.data().chunks_exact(4).map(color_over_white).collect()
}

fn color_over_white(px: &[u8]) -> Rgb {
    let (r, g, b, a) = cm::unpack(color::load(px));
    Rgb { r: (r * a + (1.0 - a)) * 255.0, g: (g * a + (1.0 - a)) * 255.0, b: (b * a + (1.0 - a)) * 255.0 }
}

fn k_means(samples: &[Rgb], k: i32, seed: i32) -> Vec<Rgb> {
    if samples.is_empty() {
        return vec![Rgb { r: 0.0, g: 0.0, b: 0.0 }];
    }
    let mut random = DotnetRandom::new(seed);
    let count = samples.len() as i32;
    let k = k.min(count) as usize;
    let mut centers: Vec<Rgb> = (0..k).map(|_| samples[random.next_below(count) as usize]).collect();
    let mut assign = vec![0usize; samples.len()];
    for _ in 0..8 {
        for (i, s) in samples.iter().enumerate() {
            let mut best = f32::MAX;
            for (c, center) in centers.iter().enumerate() {
                let d = s.dist(*center);
                if d < best {
                    best = d;
                    assign[i] = c;
                }
            }
        }
        let (mut sr, mut sg, mut sb, mut counts) = (vec![0f32; k], vec![0f32; k], vec![0f32; k], vec![0i32; k]);
        for (s, &c) in samples.iter().zip(&assign) {
            sr[c] += s.r;
            sg[c] += s.g;
            sb[c] += s.b;
            counts[c] += 1;
        }
        for c in 0..k {
            if counts[c] > 0 {
                let n = counts[c] as f32;
                centers[c] = Rgb { r: sr[c] / n, g: sg[c] / n, b: sb[c] / n };
            }
        }
    }
    centers
}

fn model_distance(color: Rgb, model: &[Rgb]) -> f32 {
    let mut best = f32::MAX;
    for &c in model {
        let d = color.dist(c);
        if d < best {
            best = d;
        }
    }
    best
}

/// Object Selection (`SmartSelection.SelectObject`): the main object inside a rectangle, found by refining
/// foreground and background colour models, smoothing the labels and keeping the main connected parts (a light
/// GrabCut).
pub fn select_object(image: &Pixmap, rect: RectI) -> Mask {
    let colors = read_colors(image);
    let (w, h) = (image.width() as i32, image.height() as i32);
    let rect = RectI::intersection(rect, RectI::new(0, 0, w, h));
    let mut result = Mask::new(w, h, 0);
    if rect.width() < 3 || rect.height() < 3 {
        return result;
    }

    let (rw, rh) = (rect.width(), rect.height());
    let mut fg = vec![false; (rw * rh) as usize];
    let band = 2.max(rw.min(rh) / 20);
    let (inner_x, inner_y) = (rw / 6, rh / 6);
    let mut random = DotnetRandom::new(5);

    let mut bg_samples = Vec::new();
    let mut outer = rect;
    outer.inflate(band * 2, band * 2);
    outer.intersect(RectI::new(0, 0, w, h));
    for y in outer.top..outer.bottom {
        for x in outer.left..outer.right {
            let in_border = x < rect.left + band || x >= rect.right - band || y < rect.top + band || y >= rect.bottom - band;
            if in_border && random.next_below(3) == 0 {
                bg_samples.push(colors[(y * w + x) as usize]);
            }
        }
    }
    let mut fg_samples = Vec::new();
    for y in inner_y..rh - inner_y {
        for x in inner_x..rw - inner_x {
            if random.next_below(3) == 0 {
                fg_samples.push(colors[((y + rect.top) * w + x + rect.left) as usize]);
            }
        }
    }

    let mut bg_model = k_means(&bg_samples, 6, 1);
    let mut fg_model = k_means(if fg_samples.is_empty() { &bg_samples } else { &fg_samples }, 6, 2);

    for iteration in 0..5 {
        par_chunks_mut(&mut fg, rw as usize, |start, row| {
            let y = (start / rw as usize) as i32;
            for (x, label) in row.iter_mut().enumerate() {
                let x = x as i32;
                let border = x < band || y < band || x >= rw - band || y >= rh - band;
                let c = colors[((y + rect.top) * w + x + rect.left) as usize];
                // Pixels close to the centre get a small foreground prior.
                let cx = (x as f32 - rw as f32 / 2.0) / (rw as f32 / 2.0);
                let cy = (y as f32 - rh as f32 / 2.0) / (rh as f32 / 2.0);
                let prior = 1.0 + (cx * cx + cy * cy) * 0.35;
                *label = !border && model_distance(c, &fg_model) * prior < model_distance(c, &bg_model);
            }
        });
        fg = majority_filter(&fg, rw, rh, 2);
        if iteration < 4 {
            let (mut new_fg, mut new_bg) = (Vec::new(), bg_samples.clone());
            for i in (0..fg.len()).step_by(2) {
                let c = colors[((i as i32 / rw + rect.top) * w + i as i32 % rw + rect.left) as usize];
                if fg[i] {
                    new_fg.push(c);
                } else if random.next_below(4) == 0 {
                    new_bg.push(c);
                }
            }
            if new_fg.len() > 10 {
                fg_model = k_means(&new_fg, 6, iteration + 3);
            }
            bg_model = k_means(&new_bg, 6, iteration + 13);
        }
    }

    let fg = keep_largest_component(&fg, rw, rh);
    let fg = fill_holes(&fg, rw, rh);

    let data = result.make_mut();
    for y in 0..rh {
        for x in 0..rw {
            if fg[(y * rw + x) as usize] {
                data.set(x + rect.left, y + rect.top, 255);
            }
        }
    }
    mask_ops::blur(data, 1.5);
    result
}

/// Select > Subject (`SmartSelection.SelectSubject`): Object Selection over all but a thin border.
pub fn select_subject(image: &Pixmap) -> Mask {
    let (w, h) = (image.width() as i32, image.height() as i32);
    let inset = 2.max(w.min(h) / 40);
    select_object(image, RectI::new(inset, inset, w - inset, h - inset))
}

fn majority_filter(labels: &[bool], w: i32, h: i32, radius: i32) -> Vec<bool> {
    let stride = (w + 1) as usize;
    let mut integral = vec![0i32; stride * (h + 1) as usize];
    for y in 0..h as usize {
        let mut row = 0;
        for x in 0..w as usize {
            row += labels[y * w as usize + x] as i32;
            integral[(y + 1) * stride + x + 1] = integral[y * stride + x + 1] + row;
        }
    }
    let mut result = vec![false; labels.len()];
    for y in 0..h {
        for x in 0..w {
            let (x0, y0, x1, y1) = ((x - radius).max(0) as usize, (y - radius).max(0) as usize, (x + radius + 1).min(w) as usize, (y + radius + 1).min(h) as usize);
            let sum = integral[y1 * stride + x1] - integral[y0 * stride + x1] - integral[y1 * stride + x0] + integral[y0 * stride + x0];
            let area = ((x1 - x0) * (y1 - y0)) as i32;
            result[(y * w + x) as usize] = sum * 2 > area;
        }
    }
    result
}

/// Connected parts (4-way) of the pixels equal to `value`: each pixel's part, or -1, and each part's size.
fn label(mask: &[bool], w: i32, h: i32, value: bool) -> (Vec<i32>, Vec<i32>) {
    let mut labels = vec![-1i32; mask.len()];
    let mut sizes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if mask[start] != value || labels[start] >= 0 {
            continue;
        }
        let label = sizes.len() as i32;
        let mut size = 0;
        stack.push(start);
        labels[start] = label;
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = (i as i32 % w, i as i32 / w);
            for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                let ni = (ny * w + nx) as usize;
                if mask[ni] != value || labels[ni] >= 0 {
                    continue;
                }
                labels[ni] = label;
                stack.push(ni);
            }
        }
        sizes.push(size);
    }
    (labels, sizes)
}

fn keep_largest_component(fg: &[bool], w: i32, h: i32) -> Vec<bool> {
    let (labels, sizes) = label(fg, w, h, true);
    if sizes.len() <= 1 {
        return fg.to_vec();
    }
    // `Array.IndexOf(sizes, sizes.Max())`: the first of the largest.
    let max = *sizes.iter().max().unwrap();
    let largest = sizes.iter().position(|&s| s == max).unwrap() as i32;
    // Parts at least 15% of the largest one stay, for objects in several pieces.
    let limit = sizes[largest as usize] as f32 * 0.15;
    labels.iter().map(|&l| l >= 0 && (l == largest || sizes[l as usize] as f32 > limit)).collect()
}

fn fill_holes(fg: &[bool], w: i32, h: i32) -> Vec<bool> {
    let (labels, sizes) = label(fg, w, h, false);
    let mut touches_border = vec![false; sizes.len()];
    let mut touch = |i: i32| {
        let l = labels[i as usize];
        if l >= 0 {
            touches_border[l as usize] = true;
        }
    };
    for x in 0..w {
        touch(x);
        touch((h - 1) * w + x);
    }
    for y in 0..h {
        touch(y * w);
        touch(y * w + w - 1);
    }
    fg.iter().zip(&labels).map(|(&f, &l)| f || (l >= 0 && !touches_border[l as usize])).collect()
}

/// Quick Selection's growth step (`SmartSelection.QuickSelect`): from the pixels under the brush into similar
/// colours, stopping at strong edges and within a distance of the stroke.
pub fn quick_select(image: &Pixmap, stroke_points: &[Point], brush_radius: f32, edges: &LiveWire) -> Mask {
    // Only the pixels around the stroke are read, not the whole image, as this runs on every step of a drag.
    let color_at = |i: usize| color_over_white(&image.data()[i * 4..i * 4 + 4]);
    let (w, h) = (image.width() as i32, image.height() as i32);
    let mut result = Mask::new(w, h, 0);
    let Some(first) = stroke_points.first() else { return result };

    let max_distance = brush_radius * 4.0 + 10.0;
    let mut area = Rect::from_xywh(first.x, first.y, 0.0, 0.0);
    for p in stroke_points {
        area = Rect::union(area, Rect::from_xywh(p.x, p.y, 0.0, 0.0));
    }
    area.inflate(max_distance, max_distance);
    let mut window = area.round();
    window.intersect(RectI::new(0, 0, w, h));

    let mut seeds = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    let mut visited = vec![false; (w * h) as usize];
    let r = brush_radius.ceil() as i32;
    for p in stroke_points {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r * r {
                    continue;
                }
                let (x, y) = (p.x as i32 + dx, p.y as i32 + dy);
                if x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let i = (y * w + x) as usize;
                if visited[i] {
                    continue;
                }
                visited[i] = true;
                seeds.push(color_at(i));
                queue.push_back(i);
            }
        }
    }
    let model = k_means(&seeds, 4.min(seeds.len() as i32), 3);
    let mut spread = 0f32;
    for &s in &seeds {
        spread += model_distance(s, &model);
    }
    spread /= 1.max(seeds.len()) as f32;
    let threshold = max_nan(30.0 * 30.0, spread * 6.0);
    let mut max_gradient = 0f32;
    for y in window.top..window.bottom {
        for x in window.left..window.right {
            max_gradient = max_nan(max_gradient, edges.gradient_at(x, y));
        }
    }
    let edge_limit = max_gradient * 0.35;

    let data = result.make_mut();
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        data.set(x, y, 255);
        for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
            if nx < window.left || ny < window.top || nx >= window.right || ny >= window.bottom {
                continue;
            }
            let ni = (ny * w + nx) as usize;
            if visited[ni] {
                continue;
            }
            visited[ni] = true;
            if edges.gradient_at(nx, ny) > edge_limit || model_distance(color_at(ni), &model) > threshold {
                continue;
            }
            queue.push_back(ni);
        }
    }
    mask_ops::smooth(&result, 1.0)
}

/// Red Eye (`SmartSelection.RemoveRedEye`): desaturates and darkens the strongly red pixels inside an area given in
/// document coordinates, on a layer whose top-left pixel is at `offset`. `pupil_size` and `darken` are percentages.
pub fn remove_red_eye(image: &mut Pixmap, offset: PointI, area: RectI, pupil_size: f32, darken: f32) {
    let mut area = area;
    area.offset(-offset.x, -offset.y);
    area.intersect(RectI::new(0, 0, image.width() as i32, image.height() as i32));
    if area.is_empty() {
        return;
    }
    // `SKRectI.MidX`: whole pixels.
    let (cx, cy) = ((area.left + area.width() / 2) as f32, (area.top + area.height() / 2) as f32);
    let radius = max_nan(1.0, area.width().min(area.height()) as f32 / 2.0) * clamp(pupil_size / 50.0, 0.2, 2.0);
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            let (mut r, mut g, mut b, a) = cm::unpack(pixel(image, x, y));
            let redness = r - (g + b) / 2.0;
            if r < 0.25 || redness < 0.12 {
                continue;
            }
            let (dx, dy) = ((x as f32 - cx) / radius, (y as f32 - cy) / radius);
            let falloff = clamp(1.4 - (dx * dx + dy * dy).sqrt(), 0.0, 1.0);
            let strength = clamp(redness * 3.0, 0.0, 1.0) * falloff;
            if strength <= 0.0 {
                continue;
            }
            let target = (g + b) / 2.0 * (1.0 - darken / 100.0);
            r += (target - r) * strength;
            g += (g * (1.0 - darken / 100.0) - g) * strength;
            b += (b * (1.0 - darken / 100.0) - b) * strength;
            set_pixel(image, x, y, cm::pack_unpremul(r, g, b, a));
        }
    }
}
