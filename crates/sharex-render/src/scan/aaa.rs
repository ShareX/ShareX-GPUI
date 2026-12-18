//! Skia m119's analytic antialiasing (`SkScan_AAAPath.cpp`): the exact coverage of a path's trapezoids between
//! scan lines, accumulated into a mask or row runs and blitted onto an A8 target.

use super::builder;
use super::edge::{Edge, DEFAULT_ACCURACY};
use super::fixed::*;
use super::path_info;
use super::target::Target;
use tiny_skia::{FillRule, IntRect, Path, Rect};

// --- Alpha helpers ---------------------------------------------------------------------------------------------------

/// `SkAlphaRuns::CatchOverflow` on `a + delta` (256 becomes 255), as `add_alpha` does.
#[inline]
fn add_alpha(a: &mut u8, delta: u8) {
    let v = *a as i32 + delta as i32;
    *a = (v - (v >> 8)) as u8;
}

#[inline]
fn safely_add_alpha(a: &mut u8, delta: u8) {
    *a = (*a as i32 + delta as i32).min(255) as u8;
}

fn trapezoid_to_alpha(l1: Fixed, l2: Fixed) -> u8 {
    let area = (l1 + l2) / 2;
    (area >> 8) as u8
}

fn partial_triangle_to_alpha(a: Fixed, b: Fixed) -> u8 {
    let area = (a >> 11).wrapping_mul(a >> 11).wrapping_mul(b >> 11);
    ((area >> 8) & 0xFF) as u8
}

fn get_partial_alpha_h(alpha: u8, partial_height: Fixed) -> u8 {
    fixed_round_to_int((alpha as i32).wrapping_mul(partial_height)) as u8
}

fn get_partial_alpha(alpha: u8, full_alpha: u8) -> u8 {
    ((alpha as i32 * full_alpha as i32) >> 8) as u8
}

fn fixed_to_alpha(f: Fixed) -> u8 {
    get_partial_alpha_h(0xFF, f)
}

fn approximate_intersection(mut l1: Fixed, mut r1: Fixed, mut l2: Fixed, mut r2: Fixed) -> Fixed {
    if l1 > r1 {
        std::mem::swap(&mut l1, &mut r1);
    }
    if l2 > r2 {
        std::mem::swap(&mut l2, &mut r2);
    }
    (l1.max(l2) + r1.min(r2)) / 2
}

fn compute_alpha_above_line(alphas: &mut [u8], l: Fixed, r: Fixed, dy: Fixed, full_alpha: u8) {
    let rr = fixed_ceil_to_int(r);
    if rr == 0 {
        return;
    }
    if rr == 1 {
        alphas[0] = get_partial_alpha((((rr << 17) - l - r) >> 9) as u8, full_alpha);
    } else {
        let first = FIXED1 - l;
        let last = r - ((rr - 1) << 16);
        let first_h = fixed_mul(first, dy);
        alphas[0] = (fixed_mul(first, first_h) >> 9) as u8;
        let mut alpha16 = first_h.wrapping_add(dy >> 1);
        for a in alphas.iter_mut().take((rr - 1) as usize).skip(1) {
            *a = (alpha16 >> 8) as u8;
            alpha16 = alpha16.wrapping_add(dy);
        }
        alphas[(rr - 1) as usize] = full_alpha.wrapping_sub(partial_triangle_to_alpha(last, dy));
    }
}

fn compute_alpha_below_line(alphas: &mut [u8], l: Fixed, r: Fixed, dy: Fixed, full_alpha: u8) {
    let rr = fixed_ceil_to_int(r);
    if rr == 0 {
        return;
    }
    if rr == 1 {
        alphas[0] = get_partial_alpha(trapezoid_to_alpha(l, r), full_alpha);
    } else {
        let first = FIXED1 - l;
        let last = r - ((rr - 1) << 16);
        let last_h = fixed_mul(last, dy);
        alphas[(rr - 1) as usize] = (fixed_mul(last, last_h) >> 9) as u8;
        let mut alpha16 = last_h.wrapping_add(dy >> 1);
        let mut i = rr - 2;
        while i > 0 {
            alphas[i as usize] = ((alpha16 >> 8) & 0xFF) as u8;
            alpha16 = alpha16.wrapping_add(dy);
            i -= 1;
        }
        alphas[0] = full_alpha.wrapping_sub(partial_triangle_to_alpha(first, dy));
    }
}

// --- Additive blitters -----------------------------------------------------------------------------------------------

/// `MaskAdditiveBlitter`: alphas added into a mask over the path's bounds, blitted at the end. Rows are `width`
/// bytes apart from byte 1 of the storage, so x = left - 1 lands in the byte before (Skia's precision slack).
struct MaskBlitter {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    clip: IntRect,
    storage: Vec<u8>,
}

impl MaskBlitter {
    #[inline]
    fn index(&self, x: i32, y: i32) -> usize {
        (1 + (y - self.top) * self.width + (x - self.left)) as usize
    }
    fn add(&mut self, x: i32, y: i32, a: u8) {
        let i = self.index(x, y);
        add_alpha(&mut self.storage[i], a);
    }
    fn add_safe(&mut self, x: i32, y: i32, a: u8) {
        let i = self.index(x, y);
        safely_add_alpha(&mut self.storage[i], a);
    }
    fn set(&mut self, x: i32, y: i32, a: u8) {
        let i = self.index(x, y);
        self.storage[i] = a;
    }
    fn blit_v(&mut self, x: i32, y: i32, height: i32, alpha: u8) {
        if alpha == 0 {
            return;
        }
        for i in 0..height {
            self.set(x, y + i, alpha);
        }
    }
    fn blit_rect(&mut self, x: i32, y: i32, width: i32, height: i32) {
        for j in 0..height {
            for i in 0..width {
                self.set(x + i, y + j, 0xFF);
            }
        }
    }
    fn blit_anti_rect(&mut self, x: i32, y: i32, width: i32, height: i32, la: u8, ra: u8) {
        self.blit_v(x, y, height, la);
        self.blit_v(x + 1 + width, y, height, ra);
        self.blit_rect(x + 1, y, width, height);
    }
}

/// `RunBasedAdditiveBlitter` (and `SafeRLEAdditiveBlitter` when `safe`): one row of alphas, flushed to the target
/// with its alphas snapped when the walk moves to another row.
struct RunBlitter {
    safe: bool,
    left: i32,
    width: i32,
    top: i32,
    curr_y: i32,
    row: Vec<u8>,
}

impl RunBlitter {
    fn check(&self, x: i32, width: i32) -> bool {
        x >= 0 && x + width <= self.width
    }
    fn flush(&mut self, target: &mut Target) {
        if self.curr_y >= self.top {
            for a in &mut self.row {
                *a = if *a > 247 { 0xFF } else if *a < 8 { 0 } else { *a };
            }
            if self.row.iter().any(|&a| a != 0) {
                target.blit_anti_h(self.left, self.curr_y, &self.row);
                self.row.iter_mut().for_each(|a| *a = 0);
            }
            self.curr_y = self.top - 1;
        }
    }
    fn check_y(&mut self, y: i32, target: &mut Target) {
        if y != self.curr_y {
            self.flush(target);
            self.curr_y = y;
        }
    }
    fn add_at(&mut self, i: usize, a: u8) {
        if self.safe {
            safely_add_alpha(&mut self.row[i], a);
        } else {
            add_alpha(&mut self.row[i], a);
        }
    }
    fn anti_h_arr(&mut self, mut x: i32, y: i32, alphas: &[u8], target: &mut Target) {
        self.check_y(y, target);
        x -= self.left;
        let mut alphas = alphas;
        let mut len = alphas.len() as i32;
        if x < 0 {
            len += x;
            alphas = &alphas[(-x) as usize..];
            x = 0;
        }
        len = len.min(self.width - x);
        for i in 0..len.max(0) {
            self.add_at((x + i) as usize, alphas[i as usize]);
        }
    }
    fn anti_h(&mut self, x: i32, y: i32, width: i32, alpha: u8, target: &mut Target) {
        self.check_y(y, target);
        let x = x - self.left;
        if self.check(x, width) {
            for i in 0..width {
                self.add_at((x + i) as usize, alpha);
            }
        }
    }
}

enum Additive {
    Mask(MaskBlitter),
    Runs(RunBlitter),
}

/// The additive blitter and the real one it blits to.
struct Blit<'a> {
    add: Additive,
    target: &'a mut Target,
}

impl Blit<'_> {
    fn is_mask(&self) -> bool {
        matches!(self.add, Additive::Mask(_))
    }
    fn anti_h1(&mut self, x: i32, y: i32, a: u8) {
        match &mut self.add {
            Additive::Mask(m) => m.add(x, y, a),
            Additive::Runs(r) => r.anti_h(x, y, 1, a, self.target),
        }
    }
    fn anti_h_w(&mut self, x: i32, y: i32, width: i32, a: u8) {
        match &mut self.add {
            Additive::Mask(m) => {
                for i in 0..width {
                    m.add(x + i, y, a);
                }
            }
            Additive::Runs(r) => r.anti_h(x, y, width, a, self.target),
        }
    }
    fn anti_h_arr(&mut self, x: i32, y: i32, alphas: &[u8]) {
        match &mut self.add {
            Additive::Mask(_) => unreachable!("the mask blitter takes alphas directly"),
            Additive::Runs(r) => r.anti_h_arr(x, y, alphas, self.target),
        }
    }
    fn flush_if_y_changed(&mut self, y: Fixed, next_y: Fixed) {
        if let Additive::Runs(r) = &mut self.add
            && fixed_floor_to_int(y) != fixed_floor_to_int(next_y)
        {
            r.flush(self.target);
        }
    }
    // `getRealBlitter()`: the mask itself in mask mode, the target otherwise.
    fn real_blit_v(&mut self, x: i32, y: i32, h: i32, a: u8) {
        match &mut self.add {
            Additive::Mask(m) => m.blit_v(x, y, h, a),
            Additive::Runs(_) => self.target.blit_v(x, y, h, a),
        }
    }
    fn real_blit_h(&mut self, x: i32, y: i32, w: i32) {
        match &mut self.add {
            Additive::Mask(m) => m.blit_rect(x, y, w, 1),
            Additive::Runs(_) => self.target.blit_h(x, y, w),
        }
    }
    fn real_blit_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        match &mut self.add {
            Additive::Mask(m) => m.blit_rect(x, y, w, h),
            Additive::Runs(_) => self.target.blit_rect(x, y, w, h),
        }
    }
    fn real_blit_anti_rect(&mut self, x: i32, y: i32, w: i32, h: i32, la: u8, ra: u8) {
        match &mut self.add {
            Additive::Mask(m) => m.blit_anti_rect(x, y, w, h, la, ra),
            Additive::Runs(_) => self.target.blit_anti_rect(x, y, w, h, la, ra),
        }
    }
    fn real_blit_anti_h2(&mut self, x: i32, y: i32, a0: u8, a1: u8) {
        // Only reached outside mask mode.
        self.target.blit_anti_h2(x, y, a0, a1);
    }
    fn real_blit_anti_h_runs(&mut self, x: i32, y: i32, alphas: &[u8]) {
        self.target.blit_anti_h(x, y, alphas);
    }
    fn mask_add(&mut self, x: i32, y: i32, a: u8, safe: bool) {
        if let Additive::Mask(m) = &mut self.add {
            if safe { m.add_safe(x, y, a) } else { m.add(x, y, a) }
        }
    }
    fn mask_set(&mut self, x: i32, y: i32, a: u8) {
        if let Additive::Mask(m) = &mut self.add {
            m.set(x, y, a);
        }
    }
    fn finish(self) {
        match self.add {
            Additive::Mask(m) => self.target.blit_mask(&m.storage[1..], m.left, m.top, m.width, m.height, m.clip),
            Additive::Runs(mut r) => r.flush(self.target),
        }
    }
}

// --- Trapezoid rows --------------------------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn blit_single_alpha(b: &mut Blit, y: i32, x: i32, alpha: u8, full_alpha: u8, no_real: bool, safe: bool) {
    if b.is_mask() {
        if full_alpha == 0xFF && !no_real {
            b.mask_set(x, y, alpha);
        } else {
            b.mask_add(x, y, get_partial_alpha(alpha, full_alpha), safe);
        }
    } else if full_alpha == 0xFF && !no_real {
        b.real_blit_v(x, y, 1, alpha);
    } else {
        b.anti_h1(x, y, get_partial_alpha(alpha, full_alpha));
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_two_alphas(b: &mut Blit, y: i32, x: i32, a1: u8, a2: u8, full_alpha: u8, no_real: bool, safe: bool) {
    if b.is_mask() {
        b.mask_add(x, y, a1, safe);
        b.mask_add(x + 1, y, a2, safe);
    } else if full_alpha == 0xFF && !no_real {
        b.real_blit_anti_h2(x, y, a1, a2);
    } else {
        b.anti_h1(x, y, a1);
        b.anti_h1(x + 1, y, a2);
    }
}

fn blit_full_alpha(b: &mut Blit, y: i32, x: i32, len: i32, full_alpha: u8, no_real: bool, safe: bool) {
    if b.is_mask() {
        for i in 0..len {
            b.mask_add(x + i, y, full_alpha, safe);
        }
    } else if full_alpha == 0xFF && !no_real {
        b.real_blit_h(x, y, len);
    } else {
        b.anti_h_w(x, y, len, full_alpha);
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_aaa_trapezoid_row(
    b: &mut Blit,
    y: i32,
    ul: Fixed,
    ur: Fixed,
    ll: Fixed,
    lr: Fixed,
    ldy: Fixed,
    rdy: Fixed,
    full_alpha: u8,
    no_real: bool,
    safe: bool,
) {
    let l = fixed_floor_to_int(ul);
    let r = fixed_ceil_to_int(lr);
    let len = r - l;
    if len == 1 {
        let alpha = trapezoid_to_alpha(ur - ul, lr - ll);
        blit_single_alpha(b, y, l, alpha, full_alpha, no_real, safe);
        return;
    }
    let n = len.max(0) as usize;
    let mut alphas = vec![full_alpha; n + 1];
    let mut temp = vec![0u8; n + 1];

    let u_l = fixed_floor_to_int(ul);
    let l_l = fixed_ceil_to_int(ll);
    if u_l + 2 == l_l {
        let first = int_to_fixed(u_l) + FIXED1 - ul;
        let second = ll - ul - first;
        let a1 = full_alpha.wrapping_sub(partial_triangle_to_alpha(first, ldy));
        let a2 = partial_triangle_to_alpha(second, ldy);
        alphas[0] = alphas[0].saturating_sub(a1);
        alphas[1] = alphas[1].saturating_sub(a2);
    } else {
        let off = (u_l - l) as usize;
        compute_alpha_below_line(&mut temp[off..], ul - int_to_fixed(u_l), ll - int_to_fixed(u_l), ldy, full_alpha);
        for i in u_l..l_l {
            let k = (i - l) as usize;
            alphas[k] = alphas[k].saturating_sub(temp[k]);
        }
    }

    let u_r = fixed_floor_to_int(ur);
    let l_r = fixed_ceil_to_int(lr);
    if u_r + 2 == l_r {
        let first = int_to_fixed(u_r) + FIXED1 - ur;
        let second = lr - ur - first;
        let a1 = partial_triangle_to_alpha(first, rdy);
        let a2 = full_alpha.wrapping_sub(partial_triangle_to_alpha(second, rdy));
        alphas[n - 2] = alphas[n - 2].saturating_sub(a1);
        alphas[n - 1] = alphas[n - 1].saturating_sub(a2);
    } else {
        let off = (u_r - l) as usize;
        compute_alpha_above_line(&mut temp[off..], ur - int_to_fixed(u_r), lr - int_to_fixed(u_r), rdy, full_alpha);
        for i in u_r..l_r {
            let k = (i - l) as usize;
            alphas[k] = alphas[k].saturating_sub(temp[k]);
        }
    }

    if b.is_mask() {
        for (i, &a) in alphas[..n].iter().enumerate() {
            b.mask_add(l + i as i32, y, a, safe);
        }
    } else if full_alpha == 0xFF && !no_real {
        b.real_blit_anti_h_runs(l, y, &alphas[..n]);
    } else {
        b.anti_h_arr(l, y, &alphas[..n]);
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_trapezoid_row(
    b: &mut Blit,
    y: i32,
    mut ul: Fixed,
    mut ur: Fixed,
    mut ll: Fixed,
    mut lr: Fixed,
    ldy: Fixed,
    rdy: Fixed,
    full_alpha: u8,
    no_real: bool,
    safe: bool,
) {
    if ul > ur {
        return;
    }
    if ll > lr {
        ll = approximate_intersection(ul, ll, ur, lr);
        lr = ll;
    }
    if ul == ur && ll == lr {
        return;
    }
    if ul > ll {
        std::mem::swap(&mut ul, &mut ll);
    }
    if ur > lr {
        std::mem::swap(&mut ur, &mut lr);
    }
    let join_left = fixed_ceil_to_fixed(ll);
    let join_rite = fixed_floor_to_fixed(ur);
    if join_left <= join_rite {
        if ul < join_left {
            let len = fixed_ceil_to_int(join_left - ul);
            if len == 1 {
                let alpha = trapezoid_to_alpha(join_left - ul, join_left - ll);
                blit_single_alpha(b, y, ul >> 16, alpha, full_alpha, no_real, safe);
            } else if len == 2 {
                let first = join_left - FIXED1 - ul;
                let second = ll - ul - first;
                let a1 = partial_triangle_to_alpha(first, ldy);
                let a2 = full_alpha.wrapping_sub(partial_triangle_to_alpha(second, ldy));
                blit_two_alphas(b, y, ul >> 16, a1, a2, full_alpha, no_real, safe);
            } else {
                blit_aaa_trapezoid_row(b, y, ul, join_left, ll, join_left, ldy, MAX_S32, full_alpha, no_real, safe);
            }
        }
        if join_left < join_rite {
            blit_full_alpha(b, y, fixed_floor_to_int(join_left), fixed_floor_to_int(join_rite - join_left), full_alpha, no_real, safe);
        }
        if lr > join_rite {
            let len = fixed_ceil_to_int(lr - join_rite);
            if len == 1 {
                let alpha = trapezoid_to_alpha(ur - join_rite, lr - join_rite);
                blit_single_alpha(b, y, join_rite >> 16, alpha, full_alpha, no_real, safe);
            } else if len == 2 {
                let first = join_rite + FIXED1 - ur;
                let second = lr - ur - first;
                let a1 = full_alpha.wrapping_sub(partial_triangle_to_alpha(first, rdy));
                let a2 = partial_triangle_to_alpha(second, rdy);
                blit_two_alphas(b, y, join_rite >> 16, a1, a2, full_alpha, no_real, safe);
            } else {
                blit_aaa_trapezoid_row(b, y, join_rite, ur, join_rite, lr, MAX_S32, rdy, full_alpha, no_real, safe);
            }
        }
    } else {
        blit_aaa_trapezoid_row(b, y, ul, ur, ll, lr, ldy, rdy, full_alpha, no_real, safe);
    }
}

// --- The edge list -----------------------------------------------------------------------------------------------------

const HEAD: usize = 0;
const TAIL: usize = 1;

fn edge_less(a: &Edge, b: &Edge) -> bool {
    let (mut va, mut vb) = (a.upper_y, b.upper_y);
    if va == vb {
        va = a.x;
        vb = b.x;
    }
    if va == vb {
        va = a.dx;
        vb = b.dx;
    }
    va < vb
}

/// `SkTQSort`: introsort, insertion sort under 33 items, heap sort when too deep. Not stable, so equal edges end up in
/// Skia's order only through the same algorithm.
pub(super) fn tqsort(v: &mut [usize], less: &impl Fn(usize, usize) -> bool) {
    let n = v.len();
    if n <= 1 {
        return;
    }
    let depth = 2 * (32 - ((n - 1) as u32).leading_zeros()) as i32;
    intro_sort(depth, v, less);
}

fn insertion_sort(v: &mut [usize], less: &impl Fn(usize, usize) -> bool) {
    for next in 1..v.len() {
        if !less(v[next], v[next - 1]) {
            continue;
        }
        let insert = v[next];
        let mut hole = next;
        loop {
            v[hole] = v[hole - 1];
            hole -= 1;
            if !(hole > 0 && less(insert, v[hole - 1])) {
                break;
            }
        }
        v[hole] = insert;
    }
}

fn heap_sort(v: &mut [usize], less: &impl Fn(usize, usize) -> bool) {
    let count = v.len();
    let sift_down = |v: &mut [usize], mut root: usize, bottom: usize| {
        let x = v[root - 1];
        let mut child = root << 1;
        while child <= bottom {
            if child < bottom && less(v[child - 1], v[child]) {
                child += 1;
            }
            if less(x, v[child - 1]) {
                v[root - 1] = v[child - 1];
                root = child;
                child = root << 1;
            } else {
                break;
            }
        }
        v[root - 1] = x;
    };
    let sift_up = |v: &mut [usize], mut root: usize, bottom: usize| {
        let x = v[root - 1];
        let start = root;
        let mut j = root << 1;
        while j <= bottom {
            if j < bottom && less(v[j - 1], v[j]) {
                j += 1;
            }
            v[root - 1] = v[j - 1];
            root = j;
            j = root << 1;
        }
        j = root >> 1;
        while j >= start {
            if less(v[j - 1], x) {
                v[root - 1] = v[j - 1];
                root = j;
                j = root >> 1;
            } else {
                break;
            }
        }
        v[root - 1] = x;
    };
    let mut i = count >> 1;
    while i > 0 {
        sift_down(v, i, count);
        i -= 1;
    }
    let mut i = count - 1;
    while i > 0 {
        v.swap(0, i);
        sift_up(v, 1, i);
        i -= 1;
    }
}

fn intro_sort(mut depth: i32, v: &mut [usize], less: &impl Fn(usize, usize) -> bool) {
    let (mut left, mut count) = (0usize, v.len());
    loop {
        if count <= 32 {
            insertion_sort(&mut v[left..left + count], less);
            return;
        }
        if depth == 0 {
            heap_sort(&mut v[left..left + count], less);
            return;
        }
        depth -= 1;
        let s = &mut v[left..left + count];
        let middle = (count - 1) >> 1;
        // SkTQSort_Partition.
        let right = count - 1;
        let pivot_value = s[middle];
        s.swap(middle, right);
        let mut new_pivot = 0;
        for l in 0..right {
            if less(s[l], pivot_value) {
                s.swap(l, new_pivot);
                new_pivot += 1;
            }
        }
        s.swap(new_pivot, right);
        let pivot_count = new_pivot;
        intro_sort(depth, &mut s[..pivot_count], less);
        left += pivot_count + 1;
        count -= pivot_count + 1;
    }
}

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
    fn has_prev(&self, i: usize) -> bool {
        i != HEAD
    }
    fn backward_insert_edge_based_on_x(&mut self, i: usize) {
        let x = self.e[i].x;
        let mut prev = self.e[i].prev;
        while self.has_prev(prev) && self.e[prev].x > x {
            prev = self.e[prev].prev;
        }
        if self.e[prev].next != i {
            self.remove(i);
            self.insert_after(i, prev);
        }
    }
    fn backward_insert_start(&self, mut prev: usize, x: Fixed) -> usize {
        while self.has_prev(prev) && self.e[prev].x > x {
            prev = self.e[prev].prev;
        }
        prev
    }
}

fn update_next_next_y(y: Fixed, next_y: Fixed, next_next_y: &mut Fixed) {
    if y > next_y && y < *next_next_y {
        *next_next_y = y;
    }
}

fn check_intersection(l: &List, i: usize, next_y: Fixed, next_next_y: &mut Fixed) {
    let p = l.e[i].prev;
    if l.has_prev(p) && l.e[p].x.wrapping_add(l.e[p].dx) > l.e[i].x.wrapping_add(l.e[i].dx) {
        *next_next_y = next_y + (FIXED1 >> DEFAULT_ACCURACY);
    }
}

fn insert_new_edges(l: &mut List, mut new_edge: usize, y: Fixed, next_next_y: &mut Fixed) {
    if l.e[new_edge].upper_y > y {
        update_next_next_y(l.e[new_edge].upper_y, y, next_next_y);
        return;
    }
    let prev = l.e[new_edge].prev;
    if l.e[prev].x <= l.e[new_edge].x {
        while l.e[new_edge].upper_y <= y {
            check_intersection(l, new_edge, y, next_next_y);
            update_next_next_y(l.e[new_edge].lower_y, y, next_next_y);
            new_edge = l.e[new_edge].next;
        }
        update_next_next_y(l.e[new_edge].upper_y, y, next_next_y);
        return;
    }
    let mut start = l.backward_insert_start(prev, l.e[new_edge].x);
    loop {
        let next = l.e[new_edge].next;
        let mut already = false;
        loop {
            if l.e[start].next == new_edge {
                already = true;
                break;
            }
            let after = l.e[start].next;
            if l.e[after].x >= l.e[new_edge].x {
                break;
            }
            start = after;
        }
        if !already {
            l.remove(new_edge);
            l.insert_after(new_edge, start);
        }
        check_intersection(l, new_edge, y, next_next_y);
        update_next_next_y(l.e[new_edge].lower_y, y, next_next_y);
        start = new_edge;
        new_edge = next;
        if l.e[new_edge].upper_y > y {
            break;
        }
    }
    update_next_next_y(l.e[new_edge].upper_y, y, next_next_y);
}

// --- Convex walk -------------------------------------------------------------------------------------------------------

fn is_smooth_one(l: &List, this: usize, next: usize) -> bool {
    let e = &l.e[this];
    if e.curve_count < 0 {
        let ddshift = e.curve_shift as u32;
        return (e.qdx.wrapping_abs() >> 1) >= (e.qddx.wrapping_abs() >> ddshift)
            && (e.qdy.wrapping_abs() >> 1) >= (e.qddy.wrapping_abs() >> ddshift)
            && ((e.qdy.wrapping_sub(e.qddy >> ddshift)) >> e.cubic_dshift) >= FIXED1;
    } else if e.curve_count > 0 {
        return (e.qdx.wrapping_abs() >> 1) >= e.qddx.wrapping_abs()
            && (e.qdy.wrapping_abs() >> 1) >= e.qddy.wrapping_abs()
            && ((e.qdy.wrapping_sub(e.qddy)) >> e.curve_shift) >= FIXED1;
    }
    let n = &l.e[next];
    n.dx.wrapping_sub(e.dx).wrapping_abs() <= FIXED1 && n.lower_y.wrapping_sub(n.upper_y) >= FIXED1
}

fn is_smooth_enough(l: &List, left: usize, rite: usize, mut curr: usize, stop_y: i32) -> bool {
    if l.e[curr].upper_y >= left_shift(stop_y, 16) {
        return false;
    }
    if l.e[left].lower_y.wrapping_add(FIXED1) < l.e[rite].lower_y {
        return is_smooth_one(l, left, curr);
    } else if l.e[left].lower_y > l.e[rite].lower_y.wrapping_add(FIXED1) {
        return is_smooth_one(l, rite, curr);
    }
    let mut next_curr = l.e[curr].next;
    if l.e[next_curr].upper_y >= left_shift(stop_y, 16) {
        return false;
    }
    if l.e[next_curr].upper_x < l.e[curr].upper_x {
        std::mem::swap(&mut curr, &mut next_curr);
    }
    is_smooth_one(l, left, curr) && is_smooth_one(l, rite, next_curr)
}

#[allow(clippy::too_many_arguments)]
fn walk_convex_edges(l: &mut List, b: &mut Blit, stop_y: i32, left_bound: Fixed, rite_bound: Fixed) {
    let mut left_e = l.e[HEAD].next;
    let mut rite_e = l.e[left_e].next;
    let mut curr_e = l.e[rite_e].next;
    let mut y = l.e[left_e].upper_y.max(l.e[rite_e].upper_y);
    let is_mask = b.is_mask();
    loop {
        while l.e[left_e].lower_y <= y {
            if !l.e[left_e].update() {
                if fixed_floor_to_int(l.e[curr_e].upper_y) >= stop_y {
                    return;
                }
                left_e = curr_e;
                curr_e = l.e[curr_e].next;
            }
        }
        while l.e[rite_e].lower_y <= y {
            if !l.e[rite_e].update() {
                if fixed_floor_to_int(l.e[curr_e].upper_y) >= stop_y {
                    return;
                }
                rite_e = curr_e;
                curr_e = l.e[curr_e].next;
            }
        }
        if fixed_floor_to_int(y) >= stop_y {
            break;
        }
        l.e[left_e].go_y(y);
        l.e[rite_e].go_y(y);
        if l.e[left_e].x > l.e[rite_e].x || (l.e[left_e].x == l.e[rite_e].x && l.e[left_e].dx > l.e[rite_e].dx) {
            std::mem::swap(&mut left_e, &mut rite_e);
        }
        let mut local_bot = l.e[left_e].lower_y.min(l.e[rite_e].lower_y);
        if is_smooth_enough(l, left_e, rite_e, curr_e, stop_y) {
            local_bot = fixed_ceil_to_fixed(local_bot);
        }
        local_bot = local_bot.min(int_to_fixed(stop_y));

        let mut left = left_bound.max(l.e[left_e].x);
        let d_left = l.e[left_e].dx;
        let mut rite = rite_bound.min(l.e[rite_e].x);
        let d_rite = l.e[rite_e].dx;
        if (d_left | d_rite) == 0 {
            let full_left = fixed_ceil_to_int(left);
            let full_rite = fixed_floor_to_int(rite);
            let partial_left = int_to_fixed(full_left) - left;
            let partial_rite = rite - int_to_fixed(full_rite);
            let full_top = fixed_ceil_to_int(y);
            let full_bot = fixed_floor_to_int(local_bot);
            let mut partial_top = int_to_fixed(full_top) - y;
            let mut partial_bot = local_bot - int_to_fixed(full_bot);
            if full_top > full_bot {
                partial_top -= FIXED1 - partial_bot;
                partial_bot = 0;
            }
            if full_rite >= full_left {
                if partial_top > 0 {
                    if partial_left > 0 {
                        b.anti_h1(full_left - 1, full_top - 1, fixed_to_alpha(fixed_mul(partial_top, partial_left)));
                    }
                    b.anti_h_w(full_left, full_top - 1, full_rite - full_left, fixed_to_alpha(partial_top));
                    if partial_rite > 0 {
                        b.anti_h1(full_rite, full_top - 1, fixed_to_alpha(fixed_mul(partial_top, partial_rite)));
                    }
                    b.flush_if_y_changed(y, y + partial_top);
                }
                if full_bot > full_top && (full_rite > full_left || fixed_to_alpha(partial_left) > 0 || fixed_to_alpha(partial_rite) > 0) {
                    b.real_blit_anti_rect(
                        full_left - 1,
                        full_top,
                        full_rite - full_left,
                        full_bot - full_top,
                        fixed_to_alpha(partial_left),
                        fixed_to_alpha(partial_rite),
                    );
                }
                if partial_bot > 0 {
                    if partial_left > 0 {
                        b.anti_h1(full_left - 1, full_bot, fixed_to_alpha(fixed_mul(partial_bot, partial_left)));
                    }
                    b.anti_h_w(full_left, full_bot, full_rite - full_left, fixed_to_alpha(partial_bot));
                    if partial_rite > 0 {
                        b.anti_h1(full_rite, full_bot, fixed_to_alpha(fixed_mul(partial_bot, partial_rite)));
                    }
                }
            } else {
                let width = rite - left;
                if width > 0 {
                    if partial_top > 0 {
                        b.anti_h_w(full_left - 1, full_top - 1, 1, fixed_to_alpha(fixed_mul(partial_top, width)));
                        b.flush_if_y_changed(y, y + partial_top);
                    }
                    if full_bot > full_top {
                        b.real_blit_v(full_left - 1, full_top, full_bot - full_top, fixed_to_alpha(width));
                    }
                    if partial_bot > 0 {
                        b.anti_h_w(full_left - 1, full_bot, 1, fixed_to_alpha(fixed_mul(partial_bot, width)));
                    }
                }
            }
            y = local_bot;
        } else {
            const SNAP_DIGIT: Fixed = FIXED1 >> 4;
            const SNAP_HALF: Fixed = SNAP_DIGIT >> 1;
            const SNAP_MASK: Fixed = -1 ^ (SNAP_DIGIT - 1);
            left += SNAP_HALF;
            rite += SNAP_HALF;
            let mut count = fixed_ceil_to_int(local_bot) - fixed_floor_to_int(y);
            let (ldy, rdy) = (l.e[left_e].dy, l.e[rite_e].dy);
            let _ = is_mask;
            if count > 1 {
                if (y as u32 & 0xFFFF_0000) as i32 != y {
                    count -= 1;
                    let next_y = fixed_ceil_to_fixed(y + 1);
                    let dy = next_y - y;
                    let next_left = left.wrapping_add(fixed_mul(d_left, dy));
                    let next_rite = rite.wrapping_add(fixed_mul(d_rite, dy));
                    blit_trapezoid_row(
                        b,
                        y >> 16,
                        left & SNAP_MASK,
                        rite & SNAP_MASK,
                        next_left & SNAP_MASK,
                        next_rite & SNAP_MASK,
                        ldy,
                        rdy,
                        get_partial_alpha_h(0xFF, dy),
                        false,
                        false,
                    );
                    b.flush_if_y_changed(y, next_y);
                    left = next_left;
                    rite = next_rite;
                    y = next_y;
                }
                while count > 1 {
                    count -= 1;
                    let next_y = y + FIXED1;
                    let next_left = left.wrapping_add(d_left);
                    let next_rite = rite.wrapping_add(d_rite);
                    blit_trapezoid_row(
                        b,
                        y >> 16,
                        left & SNAP_MASK,
                        rite & SNAP_MASK,
                        next_left & SNAP_MASK,
                        next_rite & SNAP_MASK,
                        ldy,
                        rdy,
                        0xFF,
                        false,
                        false,
                    );
                    b.flush_if_y_changed(y, next_y);
                    left = next_left;
                    rite = next_rite;
                    y = next_y;
                }
            }
            let dy = local_bot - y;
            let next_left = left.wrapping_add(fixed_mul(d_left, dy)).max(left_bound + SNAP_HALF);
            let next_rite = rite.wrapping_add(fixed_mul(d_rite, dy)).min(rite_bound + SNAP_HALF);
            blit_trapezoid_row(
                b,
                y >> 16,
                left & SNAP_MASK,
                rite & SNAP_MASK,
                next_left & SNAP_MASK,
                next_rite & SNAP_MASK,
                ldy,
                rdy,
                get_partial_alpha_h(0xFF, dy),
                false,
                false,
            );
            b.flush_if_y_changed(y, local_bot);
            left = next_left;
            rite = next_rite;
            y = local_bot;
            left -= SNAP_HALF;
            rite -= SNAP_HALF;
        }
        l.e[left_e].x = left;
        l.e[rite_e].x = rite;
        l.e[left_e].y = y;
        l.e[rite_e].y = y;
    }
}

// --- General walk ------------------------------------------------------------------------------------------------------

fn edges_too_close(l: &List, prev: Option<usize>, next: Option<usize>, lower_y: Fixed) -> bool {
    match (prev, next) {
        (Some(p), Some(n)) => l.e[n].upper_y < lower_y && l.e[p].x.wrapping_add(FIXED1) >= l.e[n].x.wrapping_sub(l.e[n].dx.wrapping_abs()),
        _ => false,
    }
}

fn edges_too_close_rite(prev_rite: i32, ul: Fixed, ll: Fixed) -> bool {
    prev_rite > fixed_floor_to_int(ul) || prev_rite > fixed_floor_to_int(ll)
}

/// `fPrev` / `fNext` as pointers: the sentinels' outer links are null.
fn prev_of(l: &List, i: usize) -> Option<usize> {
    (i != HEAD).then(|| l.e[i].prev)
}

fn next_of(l: &List, i: usize) -> Option<usize> {
    (i != TAIL).then(|| l.e[i].next)
}

#[allow(clippy::too_many_arguments)]
fn blit_saved_trapezoid(
    l: &mut List,
    b: &mut Blit,
    left_e: usize,
    lower_y: Fixed,
    lower_left: Fixed,
    lower_rite: Fixed,
    no_real: bool,
    left_clip: Fixed,
    right_clip: Fixed,
) {
    let rite_e = l.e[left_e].rite.expect("a saved trapezoid has a right edge");
    let y = fixed_floor_to_int(l.e[left_e].saved_y);
    let full_alpha = fixed_to_alpha(lower_y - int_to_fixed(y)).wrapping_sub(fixed_to_alpha(l.e[left_e].saved_y - int_to_fixed(y)));
    let too_close = full_alpha == 0xFF
        && (edges_too_close(l, prev_of(l, left_e), Some(left_e), lower_y) || edges_too_close(l, Some(rite_e), next_of(l, rite_e), lower_y));
    blit_trapezoid_row(
        b,
        y,
        l.e[left_e].saved_x.max(left_clip),
        l.e[rite_e].saved_x.min(right_clip),
        lower_left.max(left_clip),
        lower_rite.min(right_clip),
        l.e[left_e].saved_dy,
        l.e[rite_e].saved_dy,
        full_alpha,
        no_real || too_close,
        true,
    );
    l.e[left_e].rite = None;
}

#[allow(clippy::too_many_arguments)]
fn deferred_blit(
    l: &mut List,
    b: &mut Blit,
    left_e: usize,
    rite_e: usize,
    left: Fixed,
    left_dy: Fixed,
    y: Fixed,
    next_y: Fixed,
    is_integral_next_y: bool,
    left_ends: bool,
    rite_ends: bool,
    no_real: bool,
    left_clip: Fixed,
    right_clip: Fixed,
    y_shift: u32,
) {
    if let Some(r) = l.e[left_e].rite
        && r != rite_e
    {
        let rx = l.e[r].x;
        blit_saved_trapezoid(l, b, left_e, y, left, rx, no_real, left_clip, right_clip);
    }
    if l.e[left_e].rite.is_none() {
        l.e[left_e].save_xy(left, y, left_dy);
        let (rx, rdy) = (l.e[rite_e].x, l.e[rite_e].dy);
        l.e[rite_e].save_xy(rx, y, rdy);
        l.e[left_e].rite = Some(rite_e);
    }
    l.e[rite_e].go_y_shift(next_y, y_shift);
    if is_integral_next_y || left_ends || rite_ends {
        let (lx, rx) = (l.e[left_e].x, l.e[rite_e].x);
        blit_saved_trapezoid(l, b, left_e, next_y, lx, rx, no_real, left_clip, right_clip);
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_edges(
    l: &mut List,
    b: &mut Blit,
    rule: FillRule,
    inverse: bool,
    mut start_y: i32,
    stop_y: i32,
    left_clip: Fixed,
    right_clip: Fixed,
    use_deferred: bool,
    skip_intersect: bool,
    force_rle: bool,
) {
    l.e[HEAD].x = left_clip;
    l.e[HEAD].upper_x = left_clip;
    l.e[TAIL].x = right_clip;
    l.e[TAIL].upper_x = right_clip;
    let mut y = l.e[l.e[HEAD].next].upper_y.max(int_to_fixed(start_y));
    let mut next_next_y = MAX_S32;
    {
        let mut edge = l.e[HEAD].next;
        while l.e[edge].upper_y <= y {
            l.e[edge].go_y(y);
            update_next_next_y(l.e[edge].lower_y, y, &mut next_next_y);
            edge = l.e[edge].next;
        }
        update_next_next_y(l.e[edge].upper_y, y, &mut next_next_y);
    }
    let winding_mask = if rule == FillRule::EvenOdd { 1 } else { -1 };
    if inverse && int_to_fixed(start_y) != y {
        let width = fixed_floor_to_int(right_clip - left_clip);
        if fixed_floor_to_int(y) != start_y {
            b.real_blit_rect(fixed_floor_to_int(left_clip), start_y, width, fixed_floor_to_int(y) - start_y);
            start_y = fixed_floor_to_int(y);
        }
        blit_full_alpha(b, start_y, fixed_floor_to_int(left_clip), width, fixed_to_alpha(y - int_to_fixed(start_y)), false, false);
    }
    loop {
        let mut w: i32 = 0;
        let mut in_interval = inverse;
        let mut prev_x = l.e[HEAD].x;
        let mut next_y = next_next_y.min(fixed_ceil_to_fixed(y + 1));
        let is_integral_next_y = (next_y & (FIXED1 - 1)) == 0;
        let mut curr_e = l.e[HEAD].next;
        let mut left_e = HEAD;
        let mut left = left_clip;
        let mut left_dy: Fixed = 0;
        let mut left_ends = false;
        let mut prev_rite = fixed_floor_to_int(left_clip);
        next_next_y = MAX_S32;
        let mut y_shift = 0;
        if (next_y - y) & (FIXED1 >> 2) != 0 {
            y_shift = 2;
            next_y = y + (FIXED1 >> 2);
        } else if (next_y - y) & (FIXED1 >> 1) != 0 {
            y_shift = 1;
        }
        let full_alpha = fixed_to_alpha(next_y - y);
        // An `SkAAClip` being built (`forceRLE`) takes its rows left to right, so nothing goes to the target directly.
        let no_real = force_rle;
        while l.e[curr_e].upper_y <= y {
            w += l.e[curr_e].winding as i32;
            let prev_in_interval = in_interval;
            in_interval = ((w & winding_mask) == 0) == inverse;
            let is_left = in_interval && !prev_in_interval;
            let is_rite = !in_interval && prev_in_interval;
            let curr_ends = l.e[curr_e].lower_y == next_y;
            if use_deferred {
                if l.e[curr_e].rite.is_some() && !is_left {
                    let cx = l.e[curr_e].x;
                    let rx = l.e[l.e[curr_e].rite.unwrap()].x;
                    blit_saved_trapezoid(l, b, curr_e, y, cx, rx, no_real, left_clip, right_clip);
                }
                if l.e[left_e].rite == Some(curr_e) && !is_rite {
                    let cx = l.e[curr_e].x;
                    blit_saved_trapezoid(l, b, left_e, y, left, cx, no_real, left_clip, right_clip);
                }
            }
            if is_rite {
                if use_deferred {
                    deferred_blit(
                        l, b, left_e, curr_e, left, left_dy, y, next_y, is_integral_next_y, left_ends, curr_ends, no_real, left_clip,
                        right_clip, y_shift,
                    );
                } else {
                    let mut rite = l.e[curr_e].x;
                    l.e[curr_e].go_y_shift(next_y, y_shift);
                    let next_left = left_clip.max(l.e[left_e].x);
                    rite = right_clip.min(rite);
                    let next_rite = right_clip.min(l.e[curr_e].x);
                    let too_close = full_alpha == 0xFF
                        && (edges_too_close_rite(prev_rite, left, l.e[left_e].x)
                            || edges_too_close(l, Some(curr_e), next_of(l, curr_e), next_y));
                    let cdy = l.e[curr_e].dy;
                    blit_trapezoid_row(b, y >> 16, left, rite, next_left, next_rite, left_dy, cdy, full_alpha, no_real || too_close, true);
                    prev_rite = fixed_ceil_to_int(rite.max(l.e[curr_e].x));
                }
            } else {
                if is_left {
                    left = l.e[curr_e].x.max(left_clip);
                    left_dy = l.e[curr_e].dy;
                    left_e = curr_e;
                    left_ends = l.e[left_e].lower_y == next_y;
                }
                l.e[curr_e].go_y_shift(next_y, y_shift);
            }

            let next = l.e[curr_e].next;
            while l.e[curr_e].lower_y <= next_y {
                let e = &mut l.e[curr_e];
                if e.curve_count < 0 {
                    e.cubic_keep_continuous();
                    if !e.update_cubic(true) {
                        break;
                    }
                } else if e.curve_count > 0 {
                    e.quad_keep_continuous();
                    if !e.update_quadratic() {
                        break;
                    }
                } else {
                    break;
                }
            }
            if l.e[curr_e].lower_y <= next_y {
                l.remove(curr_e);
            } else {
                update_next_next_y(l.e[curr_e].lower_y, next_y, &mut next_next_y);
                let new_x = l.e[curr_e].x;
                if new_x < prev_x {
                    if l.e[left_e].rite == Some(curr_e) && use_deferred {
                        let (lx, cx) = (l.e[left_e].x, l.e[curr_e].x);
                        blit_saved_trapezoid(l, b, left_e, next_y, lx, cx, no_real, left_clip, right_clip);
                    }
                    l.backward_insert_edge_based_on_x(curr_e);
                } else {
                    prev_x = new_x;
                }
                if !skip_intersect {
                    check_intersection(l, curr_e, next_y, &mut next_next_y);
                }
            }
            curr_e = next;
        }
        if in_interval {
            if use_deferred {
                deferred_blit(
                    l, b, left_e, TAIL, left, left_dy, y, next_y, is_integral_next_y, left_ends, false, no_real, left_clip, right_clip,
                    y_shift,
                );
            } else {
                let too_close = full_alpha == 0xFF && edges_too_close(l, prev_of(l, left_e), Some(left_e), next_y);
                let lx = left_clip.max(l.e[left_e].x);
                blit_trapezoid_row(b, y >> 16, left, right_clip, lx, right_clip, left_dy, 0, full_alpha, no_real || too_close, true);
            }
        }
        if force_rle {
            b.flush_if_y_changed(y, next_y);
        }
        y = next_y;
        if y >= int_to_fixed(stop_y) {
            break;
        }
        insert_new_edges(l, curr_e, y, &mut next_next_y);
    }
}

// --- Entry -------------------------------------------------------------------------------------------------------------

/// `aaa_fill_path` with `SkScan::AAAFillPath`'s choice of blitter: fills `path` (bounds `ir`, rounded out) into
/// `target`, clipped to `clip`. `force_rle` is what an antialiased clip (`SkAAClip::setPath`) asks for: no mask
/// blitter for small paths, and rows only through the run blitter.
#[allow(clippy::too_many_arguments)]
pub fn fill(path: &Path, facts: super::Facts, rule: FillRule, inverse: bool, ir: IntRect, clip: IntRect, force_rle: bool, target: &mut Target) {
    let contained = clip.left() <= ir.left() && clip.top() <= ir.top() && clip.right() >= ir.right() && clip.bottom() >= ir.bottom();
    let convex = facts.convex;
    let mask_ok = ir.width() <= 32 && (((ir.width() as i64 + 3) & !3) * ir.height() as i64) <= 1024;
    if mask_ok && !inverse && !force_rle {
        // `try_blit_fat_anti_rect`.
        if let Some(rect) = path_info::is_rect(path) {
            let Some(r) = Rect::from_ltrb(
                rect.left().max(clip.left() as f32),
                rect.top().max(clip.top() as f32),
                rect.right().min(clip.right() as f32),
                rect.bottom().min(clip.bottom() as f32),
            ) else {
                return;
            };
            if r.width() <= 0.0 || r.height() <= 0.0 {
                return;
            }
            let rl = r.left().floor() as i32;
            let rr = r.right().ceil() as i32;
            if rr - rl >= 3 {
                target.blit_fat_anti_rect(r);
                return;
            }
        }
        let mut clip_rect = ir;
        if let Some(c) = ir.intersect(&clip) {
            clip_rect = c;
        }
        let m = MaskBlitter {
            left: ir.left(),
            top: ir.top(),
            width: ir.width() as i32,
            height: ir.height() as i32,
            clip: clip_rect,
            storage: vec![0; (ir.width() * ir.height()) as usize + 2],
        };
        let mut b = Blit { add: Additive::Mask(m), target };
        fill_path(path, facts, rule, false, convex, clip, &mut b, ir.top(), ir.bottom(), contained, true, false);
        b.finish();
    } else {
        let sect = if inverse { Some(clip) } else { ir.intersect(&clip) };
        let (left, width, top) = sect.map_or((0, 0, 0), |s| (s.left(), s.width() as i32, s.top()));
        let r = RunBlitter { safe: !(!inverse && convex), left, width, top, curr_y: top - 1, row: vec![0; width.max(0) as usize] };
        let mut b = Blit { add: Additive::Runs(r), target };
        fill_path(path, facts, rule, inverse, convex, clip, &mut b, ir.top(), ir.bottom(), contained, false, force_rle);
        b.finish();
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_path(
    path: &Path,
    facts: super::Facts,
    rule: FillRule,
    inverse: bool,
    convex: bool,
    clip: IntRect,
    b: &mut Blit,
    mut start_y: i32,
    mut stop_y: i32,
    contained: bool,
    using_mask: bool,
    force_rle: bool,
) {
    let clip_rect = Rect::from_ltrb(clip.left() as f32, clip.top() as f32, clip.right() as f32, clip.bottom() as f32).expect("clip");
    let edges = builder::build_edges(path, (!contained).then_some(&clip_rect), convex).unwrap_or_default();
    let count = edges.len();
    if count == 0 {
        if inverse {
            let (top, bottom) = (clip.top().max(start_y), clip.bottom().min(stop_y));
            if top < bottom {
                b.target.blit_rect(clip.left(), top, clip.width() as i32, bottom - top);
            }
        }
        return;
    }
    let mut e = Vec::with_capacity(count + 2);
    e.push(Edge { rite: None, upper_y: MIN_S32, lower_y: MIN_S32, x: MIN_S32, dx: 0, dy: MAX_S32, upper_x: MIN_S32, ..Edge::default() });
    e.push(Edge { rite: None, upper_y: MAX_S32, lower_y: MAX_S32, x: MAX_S32, dx: 0, dy: MAX_S32, upper_x: MAX_S32, ..Edge::default() });
    e.extend(edges);
    let mut order: Vec<usize> = (2..count + 2).collect();
    tqsort(&mut order, &|a, bb| edge_less(&e[a], &e[bb]));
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

    if !contained && start_y < clip.top() {
        start_y = clip.top();
    }
    if !contained && stop_y > clip.bottom() {
        stop_y = clip.bottom();
    }
    let mut left_bound = int_to_fixed(clip.left());
    let mut right_bound = int_to_fixed(clip.right());
    if using_mask {
        let bounds = facts.bounds;
        let (il, ir) = (bounds.left().floor() as i32, bounds.right().ceil() as i32);
        left_bound = left_bound.max(int_to_fixed(il));
        right_bound = right_bound.min(int_to_fixed(ir));
    }
    if !inverse && convex && count >= 2 {
        walk_convex_edges(&mut l, b, stop_y, left_bound, right_bound);
    } else {
        let tail_prev = l.e[TAIL].prev;
        let head_next = l.e[HEAD].next;
        let use_deferred = count as i32 > (fixed_floor_to_int(l.e[tail_prev].lower_y - l.e[head_next].upper_y) + 1) * 4;
        let skip_intersect = facts.points as i32 > (stop_y - start_y) * 2;
        walk_edges(&mut l, b, rule, inverse, start_y, stop_y, left_bound, right_bound, use_deferred, skip_intersect, force_rle);
    }
}
