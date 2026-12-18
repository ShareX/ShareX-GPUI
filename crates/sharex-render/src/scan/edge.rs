//! Skia's analytic edges (`SkAnalyticEdge`, `SkAnalyticQuadraticEdge`, `SkAnalyticCubicEdge`) with the curve setup
//! they build on (`SkQuadraticEdge::setQuadraticWithoutUpdate`, `SkCubicEdge::setCubicWithoutUpdate`).

use super::fixed::*;
use tiny_skia::Point;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EdgeType {
    #[default]
    Line,
    Quad,
    Cubic,
}

pub const DEFAULT_ACCURACY: u32 = 2;
const MAX_COEFF_SHIFT: i32 = 6;
const INVERSE_TABLE_SIZE: i32 = 1024;

/// One edge of the list `aaa` walks; `prev`, `next` and `rite` are indices into the edge arena.
#[derive(Clone, Copy, Debug, Default)]
pub struct Edge {
    pub next: usize,
    pub prev: usize,
    pub rite: Option<usize>,

    pub x: Fixed,
    pub dx: Fixed,
    pub upper_x: Fixed,
    pub y: Fixed,
    pub upper_y: Fixed,
    pub lower_y: Fixed,
    pub dy: Fixed,

    pub saved_x: Fixed,
    pub saved_y: Fixed,
    pub saved_dy: Fixed,

    pub edge_type: EdgeType,
    pub curve_count: i8,
    pub curve_shift: u8,
    pub cubic_dshift: u8,
    pub winding: i8,

    // SkQuadraticEdge's fQ* and SkCubicEdge's fC* fields (a cubic keeps fCx in qx, fCDx in qdx and so on).
    pub qx: Fixed,
    pub qy: Fixed,
    pub qdx: Fixed,
    pub qdy: Fixed,
    pub qddx: Fixed,
    pub qddy: Fixed,
    pub cdddx: Fixed,
    pub cdddy: Fixed,
    pub q_last_x: Fixed,
    pub q_last_y: Fixed,
    pub snapped_x: Fixed,
    pub snapped_y: Fixed,
}

include!("inverse_table.rs");

fn quick_inverse(x: FDot6) -> Fixed {
    if x > 0 { -INVERSE_TABLE[(1024 - x) as usize] } else { INVERSE_TABLE[(1024 + x) as usize] }
}

fn quick_div(a: FDot6, b: FDot6) -> Fixed {
    const MIN_BITS: i32 = 3;
    const MAX_ABS_A: i32 = 1 << (31 - (22 - MIN_BITS));
    let (abs_a, abs_b) = (a.wrapping_abs(), b.wrapping_abs());
    if ((1 << MIN_BITS)..INVERSE_TABLE_SIZE).contains(&abs_b) && abs_a < MAX_ABS_A {
        return a.wrapping_mul(quick_inverse(b)) >> 6;
    }
    fdot6_div(a, b)
}

/// `SkAnalyticEdge::SnapY`: y rounded to a quarter pixel.
pub fn snap_y(y: Fixed) -> Fixed {
    let accuracy = DEFAULT_ACCURACY;
    ((((y as u32).wrapping_add((FIXED1 >> (accuracy + 1)) as u32)) >> (16 - accuracy)) << (16 - accuracy)) as i32
}

fn fdy_of(dx: FDot6, dy: FDot6, slope: Fixed, abs_slope: i32) -> Fixed {
    if dx == 0 || slope == 0 {
        MAX_S32
    } else if abs_slope < INVERSE_TABLE_SIZE {
        quick_inverse(abs_slope)
    } else {
        quick_div(dy, dx).wrapping_abs()
    }
}

impl Edge {
    #[inline]
    pub fn go_y(&mut self, y: Fixed) {
        if y == self.y.wrapping_add(FIXED1) {
            self.x = self.x.wrapping_add(self.dx);
            self.y = y;
        } else if y != self.y {
            self.x = self.upper_x.wrapping_add(fixed_mul(self.dx, y.wrapping_sub(self.upper_y)));
            self.y = y;
        }
    }

    #[inline]
    pub fn go_y_shift(&mut self, y: Fixed, y_shift: u32) {
        self.y = y;
        self.x = self.x.wrapping_add(self.dx >> y_shift);
    }

    pub fn save_xy(&mut self, x: Fixed, y: Fixed, dy: Fixed) {
        self.saved_x = x;
        self.saved_y = y;
        self.saved_dy = dy;
    }

    /// `SkAnalyticEdge::setLine`.
    pub fn set_line(p0: Point, p1: Point) -> Option<Edge> {
        let accuracy = DEFAULT_ACCURACY;
        let m = (1 << DEFAULT_ACCURACY) as f32;
        let mut x0 = fdot6_to_fixed(scalar_to_fdot6(p0.x * m)) >> accuracy;
        let mut y0 = snap_y(fdot6_to_fixed(scalar_to_fdot6(p0.y * m)) >> accuracy);
        let mut x1 = fdot6_to_fixed(scalar_to_fdot6(p1.x * m)) >> accuracy;
        let mut y1 = snap_y(fdot6_to_fixed(scalar_to_fdot6(p1.y * m)) >> accuracy);
        let mut winding = 1;
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
            winding = -1;
        }
        let dy = fixed_to_fdot6(y1.wrapping_sub(y0));
        if dy == 0 {
            return None;
        }
        let dx = fixed_to_fdot6(x1.wrapping_sub(x0));
        let slope = quick_div(dx, dy);
        Some(Edge {
            x: x0,
            dx: slope,
            upper_x: x0,
            y: y0,
            upper_y: y0,
            lower_y: y1,
            dy: fdy_of(dx, dy, slope, slope.wrapping_abs()),
            edge_type: EdgeType::Line,
            winding,
            ..Edge::default()
        })
    }

    /// `SkAnalyticEdge::updateLine`.
    fn update_line(&mut self, mut x0: Fixed, mut y0: Fixed, mut x1: Fixed, mut y1: Fixed, slope: Fixed) -> bool {
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
            self.winding = -self.winding;
        }
        let dx = fixed_to_fdot6(x1.wrapping_sub(x0));
        let dy = fixed_to_fdot6(y1.wrapping_sub(y0));
        if dy == 0 {
            return false;
        }
        self.x = x0;
        self.dx = slope;
        self.upper_x = x0;
        self.y = y0;
        self.upper_y = y0;
        self.lower_y = y1;
        self.dy = fdy_of(dx, dy, slope, fixed_to_fdot6(slope).wrapping_abs());
        true
    }

    /// `SkAnalyticEdge::update`: the next line of a curve edge; false when the edge is done.
    pub fn update(&mut self) -> bool {
        if self.curve_count < 0 {
            self.update_cubic(true)
        } else if self.curve_count > 0 {
            self.update_quadratic()
        } else {
            false
        }
    }

    /// `SkAnalyticQuadraticEdge::setQuadratic`.
    pub fn set_quadratic(pts: &[Point; 3]) -> Option<Edge> {
        let shift = DEFAULT_ACCURACY as i32;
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
        let mut s = diff_to_shift(dx, dy, shift);
        if s == 0 {
            s = 1;
        } else if s > MAX_COEFF_SHIFT {
            s = MAX_COEFF_SHIFT;
        }
        let s = s as u32;
        let mut e = Edge { winding, edge_type: EdgeType::Quad, curve_count: (1i32 << s) as i8, curve_shift: (s - 1) as u8, ..Edge::default() };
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
        e.q_last_x = fdot6_to_fixed(x2);
        e.q_last_y = fdot6_to_fixed(y2);
        // The analytic edge drops the extra accuracy and snaps y.
        let acc = DEFAULT_ACCURACY;
        e.qx >>= acc;
        e.qy >>= acc;
        e.qdx >>= acc;
        e.qdy >>= acc;
        e.qddx >>= acc;
        e.qddy >>= acc;
        e.q_last_x >>= acc;
        e.q_last_y >>= acc;
        e.qy = snap_y(e.qy);
        e.q_last_y = snap_y(e.q_last_y);
        e.snapped_x = e.qx;
        e.snapped_y = e.qy;
        e.update_quadratic().then_some(e)
    }

    /// `SkAnalyticQuadraticEdge::updateQuadratic`.
    pub fn update_quadratic(&mut self) -> bool {
        let mut success = false;
        let mut count = self.curve_count as i32;
        let (mut oldx, mut oldy) = (self.qx, self.qy);
        let (mut dx, mut dy) = (self.qdx, self.qdy);
        let (mut newx, mut newy, mut new_snapped_x, mut new_snapped_y);
        let shift = self.curve_shift as u32;
        loop {
            let slope;
            count -= 1;
            if count > 0 {
                newx = oldx.wrapping_add(dx >> shift);
                newy = oldy.wrapping_add(dy >> shift);
                if (dy >> shift).wrapping_abs() >= FIXED1 * 2 {
                    let diff_y = fixed_to_fdot6(newy.wrapping_sub(self.snapped_y));
                    slope = if diff_y != 0 { quick_div(fixed_to_fdot6(newx.wrapping_sub(self.snapped_x)), diff_y) } else { MAX_S32 };
                    new_snapped_y = self.q_last_y.min(fixed_round_to_fixed(newy));
                    new_snapped_x = newx.wrapping_sub(fixed_mul(slope, newy.wrapping_sub(new_snapped_y)));
                } else {
                    new_snapped_y = self.q_last_y.min(snap_y(newy));
                    new_snapped_x = newx;
                    let diff_y = fixed_to_fdot6(new_snapped_y.wrapping_sub(self.snapped_y));
                    slope = if diff_y != 0 { quick_div(fixed_to_fdot6(newx.wrapping_sub(self.snapped_x)), diff_y) } else { MAX_S32 };
                }
                dx = dx.wrapping_add(self.qddx);
                dy = dy.wrapping_add(self.qddy);
            } else {
                newx = self.q_last_x;
                newy = self.q_last_y;
                new_snapped_y = newy;
                new_snapped_x = newx;
                let diff_y = newy.wrapping_sub(self.snapped_y) >> 10;
                slope = if diff_y != 0 { quick_div(newx.wrapping_sub(self.snapped_x) >> 10, diff_y) } else { MAX_S32 };
            }
            if slope < MAX_S32 {
                success = self.update_line(self.snapped_x, self.snapped_y, new_snapped_x, new_snapped_y, slope);
            }
            oldx = newx;
            oldy = newy;
            if !(count > 0 && !success) {
                break;
            }
        }
        let _ = (oldx, oldy);
        self.qx = newx;
        self.qy = newy;
        self.qdx = dx;
        self.qdy = dy;
        self.snapped_x = new_snapped_x;
        self.snapped_y = new_snapped_y;
        self.curve_count = count as i8;
        success
    }

    /// `SkAnalyticQuadraticEdge::keepContinuous`.
    pub fn quad_keep_continuous(&mut self) {
        self.snapped_x = self.x;
        self.snapped_y = self.y;
    }

    /// `SkAnalyticCubicEdge::setCubic` (`sortY` true).
    pub fn set_cubic(pts: &[Point; 4]) -> Option<Edge> {
        let shift_in = DEFAULT_ACCURACY as i32;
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
            edge_type: EdgeType::Cubic,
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
        e.q_last_x = fdot6_to_fixed(x3);
        e.q_last_y = fdot6_to_fixed(y3);
        let acc = DEFAULT_ACCURACY;
        e.qx >>= acc;
        e.qy >>= acc;
        e.qdx >>= acc;
        e.qdy >>= acc;
        e.qddx >>= acc;
        e.qddy >>= acc;
        e.cdddx >>= acc;
        e.cdddy >>= acc;
        e.q_last_x >>= acc;
        e.q_last_y >>= acc;
        e.qy = snap_y(e.qy);
        e.q_last_y = snap_y(e.q_last_y);
        e.snapped_y = e.qy;
        e.update_cubic(true).then_some(e)
    }

    /// `SkAnalyticCubicEdge::updateCubic`.
    pub fn update_cubic(&mut self, sort_y: bool) -> bool {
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
                newx = self.q_last_x;
                newy = self.q_last_y;
            }
            if sort_y && newy < oldy {
                newy = oldy;
            }
            let mut new_snapped_y = snap_y(newy);
            if sort_y && self.q_last_y < new_snapped_y {
                new_snapped_y = self.q_last_y;
                count = 0;
            }
            let dsy = fixed_to_fdot6(new_snapped_y.wrapping_sub(self.snapped_y));
            let slope = if dsy == 0 { MAX_S32 } else { fdot6_div(fixed_to_fdot6(newx.wrapping_sub(oldx)), dsy) };
            success = self.update_line(oldx, self.snapped_y, newx, new_snapped_y, slope);
            oldx = newx;
            oldy = newy;
            self.snapped_y = new_snapped_y;
            if !(count < 0 && !success) {
                break;
            }
        }
        self.qx = newx;
        self.qy = newy;
        self.curve_count = count as i8;
        success
    }

    /// `SkAnalyticCubicEdge::keepContinuous`.
    pub fn cubic_keep_continuous(&mut self) {
        self.qx = self.x;
        self.snapped_y = self.y;
    }
}
