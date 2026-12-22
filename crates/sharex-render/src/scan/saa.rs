//! Skia m119's supersampling antialiasing (`SkScan_SAAPath.cpp`): the path scan converted without antialiasing at 4x
//! (`sk_fill_path` with `SkEdge`s shifted up by 2), its spans accumulated into a mask (`MaskSuperBlitter`, small
//! paths) or row runs (`SuperBlitter`) and blitted onto the A8 target.

use super::builder::{self, PathEdge};
use super::fixed::*;
use super::target::Target;
use tiny_skia::{FillRule, IntRect, Path, Point, Rect};

const SHIFT: u32 = 2;
const SCALE: i32 = 1 << SHIFT;
const MASK: i32 = SCALE - 1;
const MAX_COEFF_SHIFT: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    Line,
    Quad,
    Cubic,
}

/// `SkEdge`, `SkQuadraticEdge`, `SkCubicEdge`.
#[derive(Clone, Copy, Debug, Default)]
struct Edge {
    next: usize,
    prev: usize,
    x: Fixed,
    dx: Fixed,
    first_y: i32,
    last_y: i32,
    kind: Kind,
    curve_count: i8,
    curve_shift: u8,
    cubic_dshift: u8,
    winding: i8,
    qx: Fixed,
    qy: Fixed,
    qdx: Fixed,
    qdy: Fixed,
    qddx: Fixed,
    qddy: Fixed,
    cdddx: Fixed,
    cdddy: Fixed,
    last_x: Fixed,
    last_yf: Fixed,
}

fn compute_dy(top: i32, y0: FDot6) -> FDot6 {
    left_shift(top, 6) + 32 - y0
}

impl Edge {
    fn set_line(p0: Point, p1: Point, shift: u32) -> Option<Edge> {
        let scale = (1 << (shift + 6)) as f32;
        let (mut x0, mut y0, mut x1, mut y1) = ((p0.x * scale) as i32, (p0.y * scale) as i32, (p1.x * scale) as i32, (p1.y * scale) as i32);
        let mut winding = 1;
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
            winding = -1;
        }
        let (top, bot) = (fdot6_round(y0), fdot6_round(y1));
        if top == bot {
            return None;
        }
        let slope = fdot6_div(x1 - x0, y1 - y0);
        let dy = compute_dy(top, y0);
        Some(Edge {
            x: fdot6_to_fixed(x0 + fixed_mul(slope, dy)),
            dx: slope,
            first_y: top,
            last_y: bot - 1,
            kind: Kind::Line,
            winding,
            ..Edge::default()
        })
    }

    fn update_line(&mut self, x0: Fixed, y0: Fixed, x1: Fixed, y1: Fixed) -> bool {
        let (y0, y1) = (y0 >> 10, y1 >> 10);
        let (top, bot) = (fdot6_round(y0), fdot6_round(y1));
        if top == bot {
            return false;
        }
        let (x0, x1) = (x0 >> 10, x1 >> 10);
        let slope = fdot6_div(x1 - x0, y1 - y0);
        let dy = compute_dy(top, y0);
        self.x = fdot6_to_fixed(x0 + fixed_mul(slope, dy));
        self.dx = slope;
        self.first_y = top;
        self.last_y = bot - 1;
        true
    }

    fn set_quadratic(pts: &[Point; 3], shift: u32) -> Option<Edge> {
        let scale = (1 << (shift + 6)) as f32;
        let (mut x0, mut y0) = ((pts[0].x * scale) as i32, (pts[0].y * scale) as i32);
        let (x1, y1) = ((pts[1].x * scale) as i32, (pts[1].y * scale) as i32);
        let (mut x2, mut y2) = ((pts[2].x * scale) as i32, (pts[2].y * scale) as i32);
        let mut winding = 1;
        if y0 > y2 {
            std::mem::swap(&mut x0, &mut x2);
            std::mem::swap(&mut y0, &mut y2);
            winding = -1;
        }
        if fdot6_round(y0) == fdot6_round(y2) {
            return None;
        }
        let dx = (left_shift(x1, 1) - x0 - x2) >> 2;
        let dy = (left_shift(y1, 1) - y0 - y2) >> 2;
        let mut s = diff_to_shift(dx, dy, shift as i32);
        if s == 0 {
            s = 1;
        } else if s > MAX_COEFF_SHIFT {
            s = MAX_COEFF_SHIFT;
        }
        let s = s as u32;
        let mut e = Edge { winding, kind: Kind::Quad, curve_count: (1i32 << s) as i8, curve_shift: (s - 1) as u8, ..Edge::default() };
        let a = fdot6_to_fixed_div2(x0 - x1 - x1 + x2);
        let b = fdot6_to_fixed(x1 - x0);
        e.qx = fdot6_to_fixed(x0);
        e.qdx = b + (a >> s);
        e.qddx = a >> (s - 1);
        let a = fdot6_to_fixed_div2(y0 - y1 - y1 + y2);
        let b = fdot6_to_fixed(y1 - y0);
        e.qy = fdot6_to_fixed(y0);
        e.qdy = b + (a >> s);
        e.qddy = a >> (s - 1);
        e.last_x = fdot6_to_fixed(x2);
        e.last_yf = fdot6_to_fixed(y2);
        e.update_quadratic().then_some(e)
    }

    fn update_quadratic(&mut self) -> bool {
        let mut success;
        let mut count = self.curve_count as i32;
        let (mut oldx, mut oldy) = (self.qx, self.qy);
        let (mut dx, mut dy) = (self.qdx, self.qdy);
        let (mut newx, mut newy);
        let shift = self.curve_shift as u32;
        loop {
            count -= 1;
            if count > 0 {
                newx = oldx.wrapping_add(dx >> shift);
                dx = dx.wrapping_add(self.qddx);
                newy = oldy.wrapping_add(dy >> shift);
                dy = dy.wrapping_add(self.qddy);
            } else {
                newx = self.last_x;
                newy = self.last_yf;
            }
            success = self.update_line(oldx, oldy, newx, newy);
            oldx = newx;
            oldy = newy;
            if !(count > 0 && !success) {
                break;
            }
        }
        self.qx = newx;
        self.qy = newy;
        self.qdx = dx;
        self.qdy = dy;
        self.curve_count = count as i8;
        success
    }

    fn set_cubic(pts: &[Point; 4], shift_in: u32) -> Option<Edge> {
        let scale = (1 << (shift_in + 6)) as f32;
        let p = |i: usize| ((pts[i].x * scale) as i32, (pts[i].y * scale) as i32);
        let ((mut x0, mut y0), (mut x1, mut y1), (mut x2, mut y2), (mut x3, mut y3)) = (p(0), p(1), p(2), p(3));
        let mut winding = 1;
        if y0 > y3 {
            std::mem::swap(&mut x0, &mut x3);
            std::mem::swap(&mut x1, &mut x2);
            std::mem::swap(&mut y0, &mut y3);
            std::mem::swap(&mut y1, &mut y2);
            winding = -1;
        }
        if fdot6_round(y0) == fdot6_round(y3) {
            return None;
        }
        let dx = cubic_delta_from_line(x0, x1, x2, x3);
        let dy = cubic_delta_from_line(y0, y1, y2, y3);
        let mut shift = diff_to_shift(dx, dy, 2) + 1;
        if shift > MAX_COEFF_SHIFT {
            shift = MAX_COEFF_SHIFT;
        }
        let mut up_shift = 6;
        let mut down_shift = shift + up_shift - 10;
        if down_shift < 0 {
            down_shift = 0;
            up_shift = 10 - shift;
        }
        let (s, up) = (shift as u32, up_shift as u32);
        let mut e = Edge {
            winding,
            kind: Kind::Cubic,
            curve_count: left_shift(-1, s) as i8,
            curve_shift: s as u8,
            cubic_dshift: down_shift as u8,
            ..Edge::default()
        };
        let b = left_shift(3 * (x1 - x0), up);
        let c = left_shift(3 * (x0 - x1 - x1 + x2), up);
        let d = left_shift(x3 + 3 * (x1 - x2) - x0, up);
        e.qx = fdot6_to_fixed(x0);
        e.qdx = b + (c >> s) + (d >> (2 * s));
        e.qddx = 2 * c + ((3 * d) >> (s - 1));
        e.cdddx = (3 * d) >> (s - 1);
        let b = left_shift(3 * (y1 - y0), up);
        let c = left_shift(3 * (y0 - y1 - y1 + y2), up);
        let d = left_shift(y3 + 3 * (y1 - y2) - y0, up);
        e.qy = fdot6_to_fixed(y0);
        e.qdy = b + (c >> s) + (d >> (2 * s));
        e.qddy = 2 * c + ((3 * d) >> (s - 1));
        e.cdddy = (3 * d) >> (s - 1);
        e.last_x = fdot6_to_fixed(x3);
        e.last_yf = fdot6_to_fixed(y3);
        e.update_cubic().then_some(e)
    }

    fn update_cubic(&mut self) -> bool {
        let mut success;
        let mut count = self.curve_count as i32;
        let (mut oldx, mut oldy) = (self.qx, self.qy);
        let (mut newx, mut newy);
        let ddshift = self.curve_shift as u32;
        let dshift = self.cubic_dshift as u32;
        loop {
            count += 1;
            if count < 0 {
                newx = oldx.wrapping_add(self.qdx >> dshift);
                self.qdx = self.qdx.wrapping_add(self.qddx >> ddshift);
                self.qddx = self.qddx.wrapping_add(self.cdddx);
                newy = oldy.wrapping_add(self.qdy >> dshift);
                self.qdy = self.qdy.wrapping_add(self.qddy >> ddshift);
                self.qddy = self.qddy.wrapping_add(self.cdddy);
            } else {
                newx = self.last_x;
                newy = self.last_yf;
            }
            if newy < oldy {
                newy = oldy;
            }
            success = self.update_line(oldx, oldy, newx, newy);
            oldx = newx;
            oldy = newy;
            if !(count < 0 && !success) {
                break;
            }
        }
        self.qx = newx;
        self.qy = newy;
        self.curve_count = count as i8;
        success
    }

    fn update(&mut self) -> bool {
        if self.curve_count < 0 {
            self.update_cubic()
        } else if self.curve_count > 0 {
            self.update_quadratic()
        } else {
            false
        }
    }
}

enum Combine {
    No,
    Partial,
    Total,
}

/// `SkBasicEdgeBuilder::combineVertical`.
fn combine_vertical(edge: &Edge, last: &mut Edge) -> Combine {
    if last.kind != Kind::Line || last.dx != 0 || edge.x != last.x {
        return Combine::No;
    }
    if edge.winding == last.winding {
        if edge.last_y + 1 == last.first_y {
            last.first_y = edge.first_y;
            return Combine::Partial;
        }
        if edge.first_y == last.last_y + 1 {
            last.last_y = edge.last_y;
            return Combine::Partial;
        }
        return Combine::No;
    }
    if edge.first_y == last.first_y {
        if edge.last_y == last.last_y {
            return Combine::Total;
        }
        if edge.last_y < last.last_y {
            last.first_y = edge.last_y + 1;
            return Combine::Partial;
        }
        last.first_y = last.last_y + 1;
        last.last_y = edge.last_y;
        last.winding = edge.winding;
        return Combine::Partial;
    }
    if edge.last_y == last.last_y {
        if edge.first_y > last.first_y {
            last.last_y = edge.first_y - 1;
            return Combine::Partial;
        }
        last.last_y = last.first_y - 1;
        last.first_y = edge.first_y;
        last.winding = edge.winding;
        return Combine::Partial;
    }
    Combine::No
}

fn build_edges(path: &Path, clip: Option<&Rect>, convex: bool, shift: u32) -> Vec<Edge> {
    let mut list: Vec<Edge> = Vec::new();
    for e in builder::primitives(path, clip, convex).unwrap_or_default() {
        match e {
            PathEdge::Line(p) => {
                let Some(edge) = Edge::set_line(p[0], p[1], shift) else { continue };
                let combine =
                    if edge.dx == 0 && !list.is_empty() { combine_vertical(&edge, list.last_mut().unwrap()) } else { Combine::No };
                match combine {
                    Combine::Total => {
                        list.pop();
                    }
                    Combine::Partial => {}
                    Combine::No => list.push(edge),
                }
            }
            PathEdge::Quad(p) => list.extend(Edge::set_quadratic(&p, shift)),
            PathEdge::Cubic(p) => list.extend(Edge::set_cubic(&p, shift)),
        }
    }
    list
}

// --- The super blitters ----------------------------------------------------------------------------------------------

fn coverage_to_partial_alpha(aa: i32) -> i32 {
    aa << (8 - 2 * SHIFT)
}

fn coverage_to_exact_alpha(aa: i32) -> u8 {
    let alpha = (256 >> SHIFT) * aa;
    (alpha - (alpha >> 8)) as u8
}

#[inline]
fn saturated_add(a: &mut u8, add: i32) {
    let tmp = *a as i32 + add;
    *a = (tmp - (tmp >> 8)) as u8;
}

/// `SkAlphaRuns`, kept per pixel: `add` adds a start alpha, `middle` pixels of `max`, and a stop alpha.
struct Runs {
    alpha: Vec<u8>,
}

impl Runs {
    fn add(&mut self, x: i32, start: i32, middle: i32, stop: i32, max: i32) {
        let mut x = x as usize;
        if start != 0 {
            saturated_add(&mut self.alpha[x], start);
            x += 1;
        }
        for _ in 0..middle {
            let v = self.alpha[x] as i32 + max;
            self.alpha[x] = (v - (v >> 8)) as u8;
            x += 1;
        }
        if stop != 0 {
            self.alpha[x] = (self.alpha[x] as i32 + stop) as u8;
        }
    }
    fn reset(&mut self) {
        self.alpha.iter_mut().for_each(|a| *a = 0);
    }
}

enum Super {
    /// `MaskSuperBlitter`.
    Mask { left: i32, top: i32, width: i32, height: i32, clip: IntRect, storage: Vec<u8> },
    /// `SuperBlitter`.
    Rle { curr_iy: i32, runs: Runs },
    /// The target itself, for the aliased fill (`SkScan::FillPath`).
    Direct,
}

struct Blitter<'a> {
    target: &'a mut Target,
    kind: Super,
    left: i32,
    super_left: i32,
    top: i32,
}

impl Blitter<'_> {
    fn flush(&mut self) {
        if let Super::Rle { curr_iy, runs, .. } = &mut self.kind
            && *curr_iy >= self.top
        {
            if runs.alpha.iter().any(|&a| a != 0) {
                self.target.blit_anti_h(self.left, *curr_iy, &runs.alpha);
                runs.reset();
            }
            *curr_iy = self.top - 1;
        }
    }

    fn blit_h(&mut self, x: i32, y: i32, width: i32) {
        match &mut self.kind {
            Super::Direct => self.target.blit_h(x, y, width),
            Super::Mask { left, top, width: mw, storage, .. } => {
                let iy = (y >> SHIFT) - *top;
                if iy < 0 {
                    return;
                }
                let mut x = x - left_shift(*left, SHIFT);
                let mut width = width;
                if x < 0 {
                    width += x;
                    x = 0;
                }
                let row = (iy * *mw + (x >> SHIFT)) as usize;
                let (start, stop) = (x, x + width);
                let (mut fb, fe) = (start & MASK, stop & MASK);
                let n = (stop >> SHIFT) - (start >> SHIFT) - 1;
                if n < 0 {
                    saturated_add(&mut storage[row], coverage_to_partial_alpha(fe - fb));
                } else {
                    fb = SCALE - fb;
                    let max = (1 << (8 - SHIFT)) - (((y & MASK) + 1) >> SHIFT);
                    saturated_add(&mut storage[row], coverage_to_partial_alpha(fb));
                    for i in 0..n as usize {
                        storage[row + 1 + i] = (storage[row + 1 + i] as i32 + max) as u8;
                    }
                    saturated_add(&mut storage[row + 1 + n as usize], coverage_to_partial_alpha(fe));
                }
            }
            Super::Rle { .. } => {
                let iy = y >> SHIFT;
                let mut x = x - self.super_left;
                let mut width = width;
                if x < 0 {
                    width += x;
                    x = 0;
                }
                let curr_iy = if let Super::Rle { curr_iy, .. } = &self.kind { *curr_iy } else { 0 };
                if iy != curr_iy {
                    self.flush();
                    if let Super::Rle { curr_iy, .. } = &mut self.kind {
                        *curr_iy = iy;
                    }
                }
                let (start, stop) = (x, x + width);
                let (mut fb, mut fe) = (start & MASK, stop & MASK);
                let mut n = (stop >> SHIFT) - (start >> SHIFT) - 1;
                if n < 0 {
                    fb = fe - fb;
                    n = 0;
                    fe = 0;
                } else if fb == 0 {
                    n += 1;
                } else {
                    fb = SCALE - fb;
                }
                let max = (1 << (8 - SHIFT)) - (((y & MASK) + 1) >> SHIFT);
                if let Super::Rle { runs, .. } = &mut self.kind {
                    runs.add(x >> SHIFT, coverage_to_partial_alpha(fb), n, coverage_to_partial_alpha(fe), max);
                }
            }
        }
    }

    fn blit_rect(&mut self, x: i32, mut y: i32, width: i32, mut height: i32) {
        if matches!(self.kind, Super::Direct) {
            self.target.blit_rect(x, y, width, height);
            return;
        }
        if matches!(self.kind, Super::Mask { .. }) {
            // `SkBlitter::blitRect`: a row of spans at a time.
            for _ in 0..height {
                self.blit_h(x, y, width);
                y += 1;
            }
            return;
        }
        while (y & MASK) != 0 {
            self.blit_h(x, y, width);
            y += 1;
            height -= 1;
            if height <= 0 {
                return;
            }
        }
        let start_y = y >> SHIFT;
        let stop_y = (y + height) >> SHIFT;
        let count = stop_y - start_y;
        if count > 0 {
            y += count << SHIFT;
            height -= count << SHIFT;
            let mut sx = x - self.super_left;
            let mut w = width;
            if sx < 0 {
                w += sx;
                sx = 0;
            }
            let ileft = sx >> SHIFT;
            let mut xleft = sx & MASK;
            let mut irite = (sx + w) >> SHIFT;
            let mut xrite = (sx + w) & MASK;
            if xrite == 0 {
                xrite = SCALE;
                irite -= 1;
            }
            self.flush();
            let n = irite - ileft - 1;
            if n < 0 {
                xleft = xrite - xleft;
                self.target.blit_v(ileft + self.left, start_y, count, coverage_to_exact_alpha(xleft));
            } else {
                xleft = SCALE - xleft;
                let (cl, cr) = (coverage_to_exact_alpha(xleft), coverage_to_exact_alpha(xrite));
                self.target.blit_anti_rect(ileft + self.left, start_y, n, count, cl, cr);
            }
            if let Super::Rle { curr_iy, runs } = &mut self.kind {
                *curr_iy = stop_y - 1;
                runs.reset();
            }
        }
        while height > 0 {
            self.blit_h(x, y, width);
            y += 1;
            height -= 1;
        }
    }

    fn finish(mut self) {
        match &self.kind {
            Super::Mask { left, top, width, height, clip, storage } => {
                self.target.blit_mask(storage, *left, *top, *width, *height, *clip);
            }
            Super::Rle { .. } => self.flush(),
            Super::Direct => {}
        }
    }
}

/// `InverseBlitter`: the spans between the path's spans, across the clip.
struct Spans<'a, 'b> {
    inner: &'a mut Blitter<'b>,
    inverse: Option<(i32, i32, i32)>,
}

impl Spans<'_, '_> {
    fn blit_h(&mut self, x: i32, y: i32, width: i32) {
        match &mut self.inverse {
            None => self.inner.blit_h(x, y, width),
            Some((_, _, prev)) => {
                let inv = x - *prev;
                if inv > 0 {
                    let p = *prev;
                    self.inner.blit_h(p, y, inv);
                }
                if let Some((_, _, prev)) = &mut self.inverse {
                    *prev = x + width;
                }
            }
        }
    }
    fn blit_rect(&mut self, x: i32, y: i32, width: i32, height: i32) {
        match self.inverse {
            None => self.inner.blit_rect(x, y, width, height),
            Some(_) => {
                for j in 0..height {
                    self.blit_h(x, y + j, width);
                }
            }
        }
    }
    fn prepost(&mut self, y: i32, start: bool) {
        if let Some((first, last, prev)) = &mut self.inverse {
            if start {
                *prev = *first;
            } else {
                let inv = *last - *prev;
                if inv > 0 {
                    let p = *prev;
                    self.inner.blit_h(p, y, inv);
                }
            }
        }
    }
}

// --- sk_fill_path ------------------------------------------------------------------------------------------------------

const HEAD: usize = 0;
const TAIL: usize = 1;

struct List {
    e: Vec<Edge>,
}

impl List {
    fn remove(&mut self, i: usize) {
        let (p, n) = (self.e[i].prev, self.e[i].next);
        self.e[p].next = n;
        self.e[n].prev = p;
    }
    fn insert_after(&mut self, i: usize, after: usize) {
        let n = self.e[after].next;
        self.e[i].prev = after;
        self.e[i].next = n;
        self.e[n].prev = i;
        self.e[after].next = i;
    }
    fn backward_insert_edge_based_on_x(&mut self, i: usize) {
        let x = self.e[i].x;
        let mut prev = self.e[i].prev;
        while prev != HEAD && self.e[prev].x > x {
            prev = self.e[prev].prev;
        }
        if self.e[prev].next != i {
            self.remove(i);
            self.insert_after(i, prev);
        }
    }
    fn insert_new_edges(&mut self, mut new_edge: usize, curr_y: i32) {
        if self.e[new_edge].first_y != curr_y {
            return;
        }
        let prev = self.e[new_edge].prev;
        if self.e[prev].x <= self.e[new_edge].x {
            return;
        }
        let mut start = prev;
        while start != HEAD && self.e[start].x > self.e[new_edge].x {
            start = self.e[start].prev;
        }
        loop {
            let next = self.e[new_edge].next;
            let mut already = false;
            loop {
                if self.e[start].next == new_edge {
                    already = true;
                    break;
                }
                let after = self.e[start].next;
                if self.e[after].x >= self.e[new_edge].x {
                    break;
                }
                start = after;
            }
            if !already {
                self.remove(new_edge);
                self.insert_after(new_edge, start);
            }
            start = new_edge;
            new_edge = next;
            if self.e[new_edge].first_y != curr_y {
                break;
            }
        }
    }
}

fn update_edge(e: &mut Edge, last_y: i32) -> bool {
    if last_y == e.last_y {
        return (e.curve_count < 0 && e.update_cubic()) || (e.curve_count > 0 && e.update_quadratic());
    }
    true
}

fn walk_edges(l: &mut List, rule: FillRule, b: &mut Spans, start_y: i32, stop_y: i32, right_clip: i32) {
    let mut curr_y = start_y;
    let winding_mask = if rule == FillRule::EvenOdd { 1 } else { -1 };
    loop {
        let mut w: i32 = 0;
        let mut left = 0;
        let mut curr_e = l.e[HEAD].next;
        let mut prev_x = l.e[HEAD].x;
        b.prepost(curr_y, true);
        while l.e[curr_e].first_y <= curr_y {
            let x = fixed_round_to_int(l.e[curr_e].x);
            if (w & winding_mask) == 0 {
                left = x;
            }
            w += l.e[curr_e].winding as i32;
            if (w & winding_mask) == 0 {
                let width = x - left;
                if width > 0 {
                    b.blit_h(left, curr_y, width);
                }
            }
            let next = l.e[curr_e].next;
            let new_x;
            if l.e[curr_e].last_y == curr_y {
                if l.e[curr_e].update() {
                    new_x = Some(l.e[curr_e].x);
                } else {
                    l.remove(curr_e);
                    new_x = None;
                }
            } else {
                let e = &mut l.e[curr_e];
                e.x = e.x.wrapping_add(e.dx);
                new_x = Some(e.x);
            }
            if let Some(nx) = new_x {
                if nx < prev_x {
                    l.backward_insert_edge_based_on_x(curr_e);
                } else {
                    prev_x = nx;
                }
            }
            curr_e = next;
        }
        if (w & winding_mask) != 0 {
            let width = right_clip - left;
            if width > 0 {
                b.blit_h(left, curr_y, width);
            }
        }
        b.prepost(curr_y, false);
        curr_y += 1;
        if curr_y >= stop_y {
            break;
        }
        l.insert_new_edges(curr_e, curr_y);
    }
}

fn walk_simple_edges(l: &mut List, b: &mut Spans, stop_y: i32) {
    let mut left_e = l.e[HEAD].next;
    let mut rite_e = l.e[left_e].next;
    let mut curr_e = l.e[rite_e].next;
    let mut local_top = l.e[left_e].first_y.max(l.e[rite_e].first_y);
    while local_top < stop_y {
        let local_bot = l.e[left_e].last_y.min(l.e[rite_e].last_y).min(stop_y - 1);
        if local_top > local_bot {
            return;
        }
        let (mut left, d_left) = (l.e[left_e].x, l.e[left_e].dx);
        let (mut rite, d_rite) = (l.e[rite_e].x, l.e[rite_e].dx);
        let mut count = local_bot - local_top;
        if (d_left | d_rite) == 0 {
            let (mut ll, mut rr) = (fixed_round_to_int(left), fixed_round_to_int(rite));
            if ll > rr {
                std::mem::swap(&mut ll, &mut rr);
            }
            if ll < rr {
                count += 1;
                b.blit_rect(ll, local_top, rr - ll, count);
            }
            local_top = local_bot + 1;
        } else {
            loop {
                let (mut ll, mut rr) = (fixed_round_to_int(left), fixed_round_to_int(rite));
                if ll > rr {
                    std::mem::swap(&mut ll, &mut rr);
                }
                if ll < rr {
                    b.blit_h(ll, local_top, rr - ll);
                }
                left = left.wrapping_add(d_left);
                rite = rite.wrapping_add(d_rite);
                local_top += 1;
                count -= 1;
                if count < 0 {
                    break;
                }
            }
        }
        l.e[left_e].x = left;
        l.e[rite_e].x = rite;
        if !update_edge(&mut l.e[left_e], local_bot) {
            if l.e[curr_e].first_y >= stop_y {
                return;
            }
            left_e = curr_e;
            curr_e = l.e[curr_e].next;
        }
        if !update_edge(&mut l.e[rite_e], local_bot) {
            if l.e[curr_e].first_y >= stop_y {
                return;
            }
            rite_e = curr_e;
            curr_e = l.e[curr_e].next;
        }
    }
}

fn edge_less(a: &Edge, b: &Edge) -> bool {
    let (mut va, mut vb) = (a.first_y, b.first_y);
    if va == vb {
        va = a.x;
        vb = b.x;
    }
    va < vb
}

/// `SkScan::SAAFillPath`; `force_rle` (an antialiased clip being built) keeps small paths off the mask blitter.
#[allow(clippy::too_many_arguments)]
pub fn fill(path: &Path, facts: super::Facts, rule: FillRule, inverse: bool, ir: IntRect, clip: IntRect, force_rle: bool, target: &mut Target) {
    let contained = clip.left() <= ir.left() && clip.top() <= ir.top() && clip.right() >= ir.right() && clip.bottom() >= ir.bottom();
    let convex = facts.convex;
    let sect = if inverse { Some(clip) } else { ir.intersect(&clip) };
    let (left, width, top) = sect.map_or((0, 0, 0), |s| (s.left(), s.width() as i32, s.top()));
    let mask_ok = !inverse && !force_rle && ir.width() <= 32 && (((ir.width() as i64 + 3) & !3) * ir.height() as i64) <= 1024;
    let kind = if mask_ok {
        Super::Mask {
            left: ir.left(),
            top: ir.top(),
            width: ir.width() as i32,
            height: ir.height() as i32,
            clip: ir.intersect(&clip).unwrap_or(ir),
            storage: vec![0; (ir.width() * ir.height()) as usize + 1],
        }
    } else {
        Super::Rle { curr_iy: top - 1, runs: Runs { alpha: vec![0; width.max(0) as usize] } }
    };
    let mut blitter = Blitter { target, kind, left, super_left: left_shift(left, SHIFT), top };

    sk_fill_path(path, rule, inverse, convex, ir, clip, contained, SHIFT, &mut blitter);
    blitter.finish();
}

/// `SkScan::FillPath`: the aliased fill, its bounds rounded out with Skia's conservative bias.
pub fn fill_aliased(path: &Path, facts: super::Facts, rule: FillRule, inverse: bool, clip: IntRect, target: &mut Target) {
    const BIAS: f64 = 0.5 + 1.5 / 64.0;
    // Bounds past `SkRectPriv::MakeLargeS32` (2^29 each way) are cut to it.
    let b = facts.bounds;
    const LARGE: f32 = (1 << 29) as f32;
    let (l, t, r, bt) = (b.left().max(-LARGE), b.top().max(-LARGE), b.right().min(LARGE), b.bottom().min(LARGE));
    let down = |v: f32| (v as f64 - BIAS).ceil() as i32;
    let up = |v: f32| (v as f64 + BIAS).floor() as i32;
    let ir = (l < r && t < bt)
        .then(|| IntRect::from_ltrb(down(l), down(t), up(r), up(bt)))
        .flatten()
        .filter(|r| r.width() > 0 && r.height() > 0);
    let Some(ir) = ir.filter(|r| r.intersect(&clip).is_some()) else {
        if inverse {
            target.blit_rect(clip.left(), clip.top(), clip.width() as i32, clip.height() as i32);
        }
        return;
    };
    let contained = clip.left() <= ir.left() && clip.top() <= ir.top() && clip.right() >= ir.right() && clip.bottom() >= ir.bottom();
    if inverse && ir.top() > clip.top() {
        target.blit_rect(clip.left(), clip.top(), clip.width() as i32, ir.top() - clip.top());
    }
    let convex = facts.convex;
    let mut blitter = Blitter { target, kind: Super::Direct, left: 0, super_left: 0, top: 0 };
    sk_fill_path(path, rule, inverse, convex, ir, clip, contained, 0, &mut blitter);
    if inverse && ir.bottom() < clip.bottom() {
        blitter.target.blit_rect(clip.left(), ir.bottom(), clip.width() as i32, clip.bottom() - ir.bottom());
    }
}

/// `sk_fill_path` with the edges shifted up by `shift`.
#[allow(clippy::too_many_arguments)]
fn sk_fill_path(path: &Path, rule: FillRule, inverse: bool, convex: bool, ir: IntRect, clip: IntRect, contained: bool, shift: u32, blitter: &mut Blitter) {
    // sk_fill_path.
    let shifted = IntRect::from_ltrb(
        left_shift(clip.left(), shift),
        left_shift(clip.top(), shift),
        left_shift(clip.right(), shift),
        left_shift(clip.bottom(), shift),
    )
    .expect("clip");
    let clip_rect = Rect::from_ltrb(clip.left() as f32, clip.top() as f32, clip.right() as f32, clip.bottom() as f32).expect("clip");
    let edges = build_edges(path, (!contained).then_some(&clip_rect), convex, shift);
    let count = edges.len();
    let mut spans = Spans { inner: blitter, inverse: None };
    if count == 0 {
        if inverse {
            let (t, bt) = (clip.top().max(ir.top()), clip.bottom().min(ir.bottom()));
            if t < bt {
                spans.inner.blit_rect(
                    left_shift(clip.left(), shift),
                    left_shift(t, shift),
                    left_shift(clip.width() as i32, shift),
                    left_shift(bt - t, shift),
                );
            }
        }
            return;
    }
    let mut e = Vec::with_capacity(count + 2);
    e.push(Edge { first_y: i32::MIN + 1, x: MIN_S32, ..Edge::default() });
    e.push(Edge { first_y: MAX_S32, ..Edge::default() });
    e.extend(edges);
    let mut order: Vec<usize> = (2..count + 2).collect();
    super::aaa::tqsort(&mut order, &|a, bb| edge_less(&e[a], &e[bb]));
    for w in order.windows(2) {
        e[w[0]].next = w[1];
        e[w[1]].prev = w[0];
    }
    let (first, last) = (order[0], order[count - 1]);
    e[HEAD].next = first;
    e[first].prev = HEAD;
    e[TAIL].prev = last;
    e[last].next = TAIL;
    let mut l = List { e };
    let mut start_y = left_shift(ir.top(), shift);
    let mut stop_y = left_shift(ir.bottom(), shift);
    if !contained && start_y < shifted.top() {
        start_y = shifted.top();
    }
    if !contained && stop_y > shifted.bottom() {
        stop_y = shifted.bottom();
    }
    if inverse {
        spans.inverse = Some((shifted.left(), shifted.right(), shifted.left()));
    }
    if convex && !inverse && count >= 2 {
        walk_simple_edges(&mut l, &mut spans, stop_y);
    } else {
        walk_edges(&mut l, rule, &mut spans, start_y, stop_y, shifted.right());
    }
}
