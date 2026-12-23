//! Path filling as Skia m119 does it (`SkScan::AntiFillPath`), so masks and shapes match SkiaSharp's pixel for pixel:
//! the analytic rasterizer (`SkScan_AAAPath`) for paths with few points against their size and Skia's 4x supersampling
//! (`SkScan_SAAPath`) for the rest, both ported here, and its aliased fill without antialiasing (`SkScan::FillPath`).
//!
//! Ported from Skia (BSD-3-Clause, Copyright Google Inc. and The Android Open Source Project): `SkScan_AAAPath.cpp`,
//! `SkAnalyticEdge.cpp`, `SkScan_SAAPath.cpp`, `SkScan_Path.cpp`, `SkEdge.cpp`, `SkEdgeBuilder.cpp`,
//! `SkEdgeClipper.cpp`, `SkLineClipper.cpp`, `SkGeometry.cpp`, `SkPath.cpp` (convexity, `isRect`), `SkBlitter.cpp` and
//! `SkTSort.h`, as of the m119 branch SkiaSharp 3.119 builds.
//!
//! Hairlines (strokes of width 0) are drawn by the port of Skia's hairline rasterizers in `hair`.

mod aaa;
mod builder;
mod cubics;
mod edge;
mod fixed;
pub(crate) mod geometry;
mod hair;
mod path_info;
mod saa;
pub(crate) mod target;

use crate::sk_path::SkPath;
use tiny_skia::{FillRule, IntRect, Path, PathSegment, Point};

/// A path verb (`SkPath::Verb`), from tiny-skia's segments, which keep the points the way `SkPath` stores them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Verb {
    Move,
    Line,
    Quad,
    Cubic,
    Close,
}

/// The path's verbs and points (`SkPathRef`): a move's point, a line's end, a quad's two and a cubic's three.
pub(crate) fn verbs_and_points(path: &Path) -> (Vec<Verb>, Vec<Point>) {
    let (mut verbs, mut points) = (Vec::new(), Vec::new());
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                verbs.push(Verb::Move);
                points.push(p);
            }
            PathSegment::LineTo(p) => {
                verbs.push(Verb::Line);
                points.push(p);
            }
            PathSegment::QuadTo(a, b) => {
                verbs.push(Verb::Quad);
                points.extend([a, b]);
            }
            PathSegment::CubicTo(a, b, c) => {
                verbs.push(Verb::Cubic);
                points.extend([a, b, c]);
            }
            PathSegment::Close => verbs.push(Verb::Close),
        }
    }
    (verbs, points)
}

/// `ShouldUseAAA`: a rectangle, or fewer points than half the larger side of the bounds less 10.
fn should_use_aaa(path: &Path, facts: Facts) -> bool {
    if path_info::is_rect(path).is_some() {
        return true;
    }
    let b = facts.bounds;
    (facts.points as f32) < b.width().max(b.height()) / 2.0 - 10.0
}

/// What Skia reads from the path it stores rather than from the edges it fills: its point count
/// (`SkPath::countPoints`), convexity (`SkPath::isConvex`) and bounds (`SkPath::getBounds`). A path with conics
/// stores their control points, and is filled with the quads they become, which can have more points, turn the other
/// way between them and fall short of the control points' bounds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Facts {
    pub points: usize,
    pub convex: bool,
    pub bounds: tiny_skia::Rect,
}

/// The path a fill draws: one built point by point, or one built as Skia builds it, conics included.
#[derive(Clone, Copy)]
enum Source<'a> {
    Plain(&'a Path),
    Sk(&'a SkPath),
}

impl Source<'_> {
    /// The path moved by (`dx`, `dy`) as Skia moves it for a tile (`SkPath::transform` by a translation, its facts
    /// computed again), flattened for the edge builder.
    fn at(self, dx: f32, dy: f32) -> Option<(Path, Facts)> {
        match self {
            Source::Plain(p) => {
                let moved = if dx == 0.0 && dy == 0.0 { p.clone() } else { p.clone().transform(tiny_skia::Transform::from_translate(dx, dy))? };
                let facts = Facts::of(&moved);
                Some((moved, facts))
            }
            Source::Sk(p) => {
                let moved = if dx == 0.0 && dy == 0.0 { p.clone() } else { p.translated(dx, dy) };
                Some((moved.to_path()?, Facts::of_sk(&moved)?))
            }
        }
    }
}

impl Facts {
    fn of(path: &Path) -> Self {
        Self { points: path.points().len(), convex: path_info::is_convex(path), bounds: path.bounds() }
    }

    /// The facts of a path with conics: each conic's points taken as a quad's, which is how Skia counts them and
    /// walks them for convexity.
    fn of_sk(path: &SkPath) -> Option<Self> {
        let hull = path.to_hull_path()?;
        Some(Self { points: path.count_points(), convex: path_info::is_convex(&hull), bounds: hull.bounds() })
    }
}

/// `SkDrawTiler::kMaxDim`: SkiaSharp's raster device draws onto bitmaps wider or taller than this in tiles of this
/// size, so the scan converters' fixed point never sees larger coordinates.
const MAX_DIM: i64 = 8192 - 1;

/// The coverage of `path` on a `width` x `height` mask, as SkiaSharp draws it with a white paint into a cleared
/// `Alpha8` bitmap (`SKCanvas.DrawPath`): one byte a pixel, rows top to bottom. `inverse` fills everything outside.
pub fn fill_path_mask(path: Option<&Path>, rule: FillRule, inverse: bool, anti_alias: bool, width: u32, height: u32) -> Vec<u8> {
    fill_mask(path.map(Source::Plain), rule, inverse, anti_alias, width, height)
}

/// [`fill_path_mask`] for a path built as Skia builds it, conics included (`None` when it has no segment).
pub fn fill_sk_path_mask(path: &SkPath, rule: FillRule, inverse: bool, anti_alias: bool, width: u32, height: u32) -> Vec<u8> {
    fill_mask(Some(Source::Sk(path)), rule, inverse, anti_alias, width, height)
}

fn fill_mask(source: Option<Source>, rule: FillRule, inverse: bool, anti_alias: bool, width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let mut out = vec![0u8; w * h];
    let Some((source, (path, facts))) = source.and_then(|s| Some((s, s.at(0.0, 0.0)?))) else {
        if inverse {
            out.fill(255);
        }
        return out;
    };
    let (wi, hi) = (w as i64, h as i64);
    // `SkBitmapDevice::drawPath`: an inverse fill tiles the whole device, any other the path's bounds on it.
    let mut src = (0i64, 0i64, wi, hi);
    let mut tiled = wi > MAX_DIM || hi > MAX_DIM;
    if tiled && !inverse {
        let b = facts.bounds;
        let (l, t, r, bt) = (b.left().floor() as i32 as i64, b.top().floor() as i32 as i64, b.right().ceil() as i32 as i64, b.bottom().ceil() as i32 as i64);
        let (l, t, r, bt) = (l.max(0), t.max(0), r.min(wi), bt.min(hi));
        if l >= r || t >= bt {
            return out;
        }
        src = (l, t, r, bt);
        tiled = r > MAX_DIM || bt > MAX_DIM;
    }
    if !tiled {
        // Untiled: the whole device is the clip, but nothing is drawn past MAX_DIM, so the tile need not be larger.
        let (tw, th) = (wi.min(MAX_DIM + 1) as i32, hi.min(MAX_DIM + 1) as i32);
        let tw = if wi > MAX_DIM { tw } else { wi as i32 };
        let th = if hi > MAX_DIM { th } else { hi as i32 };
        let clip = (0, 0, wi.min(i32::MAX as i64) as i32, hi.min(i32::MAX as i64) as i32);
        let tile = draw_tile(&path, facts, rule, inverse, anti_alias, tw, th, clip);
        copy_tile(&mut out, w, &tile, 0, 0);
        return out;
    }
    let mut origin = (src.0 - MAX_DIM, src.1);
    loop {
        if origin.0 >= src.2 - MAX_DIM {
            origin = (src.0, origin.1 + MAX_DIM);
        } else {
            origin.0 += MAX_DIM;
        }
        let done = origin.0 >= src.2 - MAX_DIM && origin.1 >= src.3 - MAX_DIM;
        let (tw, th) = ((wi - origin.0).min(MAX_DIM), (hi - origin.1).min(MAX_DIM));
        if tw > 0 && th > 0 {
            if let Some((moved, facts)) = source.at(-origin.0 as f32, -origin.1 as f32) {
                let tile = draw_tile(&moved, facts, rule, inverse, anti_alias, tw as i32, th as i32, (0, 0, tw as i32, th as i32));
                copy_tile(&mut out, w, &tile, origin.0 as usize, origin.1 as usize);
            }
        }
        if done {
            break;
        }
    }
    out
}

fn copy_tile(out: &mut [u8], stride: usize, tile: &target::Target, x: usize, y: usize) {
    let tw = tile.width as usize;
    for (row, line) in tile.data.chunks_exact(tw.max(1)).enumerate() {
        let start = (y + row) * stride + x;
        let n = tw.min(stride - x);
        out[start..start + n].copy_from_slice(&line[..n]);
    }
}

/// `SkDraw::drawPath` onto one tile: `SkScan::AntiFillPath` or `SkScan::FillPath` with the device clip `clip`
/// (left, top, right, bottom), into a `tw` x `th` buffer at the device's origin.
fn draw_tile(path: &Path, facts: Facts, rule: FillRule, inverse: bool, anti_alias: bool, tw: i32, th: i32, clip: (i32, i32, i32, i32)) -> target::Target {
    let mut t = target::Target::new(tw, th);
    let clip = IntRect::from_ltrb(clip.0, clip.1, clip.2, clip.3).expect("clip");
    draw(path, facts, rule, inverse, anti_alias, clip, false, &mut t);
    t
}

/// The path's bounds rounded out as `safeRoundOut` does: pinned to 32 bits, then cut to a quarter of that range.
fn round_out(b: tiny_skia::Rect) -> Option<IntRect> {
    let limit = (i32::MAX >> 2) as i64;
    let pin = |v: f32| (v as i32 as i64).clamp(-limit, limit) as i32;
    IntRect::from_ltrb(pin(b.left().floor()), pin(b.top().floor()), pin(b.right().ceil()), pin(b.bottom().ceil()))
        .filter(|r| r.width() > 0 && r.height() > 0)
}

/// `SkScan::AntiFillPath` or `SkScan::FillPath` into `t` with the device clip `clip`; `force_rle` as an `SkAAClip`
/// asks for it.
#[allow(clippy::too_many_arguments)]
fn draw(path: &Path, facts: Facts, rule: FillRule, inverse: bool, anti_alias: bool, clip: IntRect, force_rle: bool, t: &mut target::Target) {
    if !anti_alias {
        saa::fill_aliased(path, facts, rule, inverse, clip, t);
        return;
    }
    let full = |t: &mut target::Target| t.blit_rect(clip.left(), clip.top(), clip.width() as i32, clip.height() as i32);
    let Some(ir) = round_out(facts.bounds) else {
        if inverse {
            full(t);
        }
        return;
    };
    let clipped = if inverse { Some(clip) } else { ir.intersect(&clip) };
    let Some(clipped) = clipped else {
        if inverse {
            full(t);
        }
        return;
    };
    // `rect_overflows_short_shift`: past what supersampling's fixed point holds, Skia fills without antialiasing.
    let overflows = |v: i32| !(-8192..8192).contains(&v);
    if overflows(clipped.left()) || overflows(clipped.top()) || overflows(clipped.right()) || overflows(clipped.bottom()) {
        saa::fill_aliased(path, facts, rule, inverse, clip, t);
        return;
    }
    // The antialiasing can't take a clip past 32767 (`kMaxClipCoord`), so it is cut there.
    let clip = clip.intersect(&IntRect::from_ltrb(0, 0, 32767, 32767).expect("limit")).unwrap_or(clip);
    // `SkScanClipper`: an `SkRectClipBlitter` when the clip cuts the path's bounds on the left or the right. Only the
    // record of masked pixels and the write log depend on it, so a plain A8 fill leaves it off.
    t.rect_clipped = (t.masked.is_some() || t.log.is_some()) && (clip.left() > ir.left() || clip.right() < ir.right());
    t.clip_rect = clip;
    if inverse && ir.top() > clip.top() {
        t.blit_rect(clip.left(), clip.top(), clip.width() as i32, ir.top() - clip.top());
    }
    if should_use_aaa(path, facts) {
        aaa::fill(path, facts, rule, inverse, ir, clip, force_rle, t);
    } else {
        saa::fill(path, facts, rule, inverse, ir, clip, force_rle, t);
    }
    if inverse && ir.bottom() < clip.bottom() {
        t.blit_rect(clip.left(), ir.bottom(), clip.width() as i32, clip.bottom() - ir.bottom());
    }
}

/// The coverage of an antialiased clip to `path` on a `width` x `height` device (`SKCanvas.ClipPath(path, op, true)`
/// on a raster canvas, `SkAAClip::setPath`): the path filled within its bounds rounded out (the whole device for an
/// inverse fill) with `forceRLE`, which keeps small paths off the mask blitters, so the edge pixels can come out a
/// level or two from a fill of the same path ([`fill_sk_path_mask`]).
pub fn clip_sk_path_mask(path: &SkPath, rule: FillRule, inverse: bool, width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width.max(1).min(i32::MAX as u32), height.max(1).min(i32::MAX as u32));
    clip_sk_path_mask_within(path, rule, inverse, width, height, IntRect::from_xywh(0, 0, w, h).expect("device"))
}

/// [`clip_sk_path_mask`] within the current clip's bounds `within` (`SkRasterClip::op` builds the new clip there).
pub(crate) fn clip_sk_path_mask_within(path: &SkPath, rule: FillRule, inverse: bool, width: u32, height: u32, within: IntRect) -> Vec<u8> {
    let (w, h) = (width.max(1).min(i32::MAX as u32) as i32, height.max(1).min(i32::MAX as u32) as i32);
    let mut t = target::Target::new(w, h);
    let device = IntRect::from_xywh(0, 0, w as u32, h as u32).expect("device");
    let Some(device) = device.intersect(&within) else { return t.data };
    if let Some((flat, facts)) = Source::Sk(path).at(0.0, 0.0) {
        let snug = if inverse { Some(device) } else { round_out(facts.bounds).and_then(|ir| ir.intersect(&device)) };
        if let Some(snug) = snug {
            draw(&flat, facts, rule, inverse, true, snug, true, &mut t);
        }
    } else if inverse {
        t.blit_rect(device.left(), device.top(), device.width() as i32, device.height() as i32);
    }
    t.data
}

/// Every write a fill of `path` makes on a `width` x `height` device, in the order Skia's blitter gets them
/// (`SkScan::AntiFillPath` or `SkScan::FillPath` through an `SkRasterClip`), with the call each came through.
/// `clip` is the device clip's bounds; `through_aa_clip` says an antialiased clip wraps the blitter
/// (`SkAAClipBlitter`), which makes an antialiased fill force run-length blitting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_sk_path_writes(
    path: &SkPath,
    rule: FillRule,
    inverse: bool,
    anti_alias: bool,
    width: u32,
    height: u32,
    clip: IntRect,
    through_aa_clip: bool,
) -> Vec<target::Write> {
    let (w, h) = (width.max(1).min(i32::MAX as u32) as i32, height.max(1).min(i32::MAX as u32) as i32);
    let mut t = target::Target::log_only(w, h);
    match Source::Sk(path).at(0.0, 0.0) {
        Some((flat, facts)) => draw(&flat, facts, rule, inverse, anti_alias, clip, through_aa_clip && anti_alias, &mut t),
        None if inverse => t.blit_rect(clip.left(), clip.top(), clip.width() as i32, clip.height() as i32),
        None => {}
    }
    t.log.take().unwrap_or_default()
}

/// What a path fill hands SkiaSharp's raster pipeline blitter when the paint has a shader (an image drawn through a
/// rotation, a skew or a perspective is filled as its transformed rectangle): the coverage of each pixel, and which
/// fully covered ones come through a mask rather than as runs, since the two round differently on a colour target.
pub struct PathCoverage {
    /// The pixels `alpha` and `masked` hold: `width` x `height` from (`left`, `top`), rows top to bottom.
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// The coverage, 255 being all of the pixel.
    pub alpha: Vec<u8>,
    /// Whether the pixel was drawn through `blitMask` (`blitV`, `blitAntiH2` and the small-path mask blitters do).
    pub masked: Vec<bool>,
}

/// The coverage of a non-inverse fill of `path` on a `width` x `height` device clipped to its bounds (`SKCanvas.DrawPath`
/// with `SkScan::AntiFillPath`, or `SkScan::FillPath` without antialiasing), cut to the pixels it can reach. Unlike
/// [`fill_path_mask`] this draws the device in one piece, so it is meant for devices at most 8191 pixels each way:
/// Skia's raster device tiles larger ones (`SkDrawTiler`), and a caller drawing on one fills each tile with the path
/// moved by the tile's origin. `None` when nothing is covered.
pub fn fill_path_coverage(path: &Path, rule: FillRule, anti_alias: bool, width: u32, height: u32) -> Option<PathCoverage> {
    coverage(path, Facts::of(path), rule, anti_alias, width, height)
}

fn coverage(path: &Path, facts: Facts, rule: FillRule, anti_alias: bool, width: u32, height: u32) -> Option<PathCoverage> {
    let (w, h) = (width.min(i32::MAX as u32) as i32, height.min(i32::MAX as u32) as i32);
    let clip = IntRect::from_xywh(0, 0, width.max(1), height.max(1))?;
    // Everything a fill writes lies within the bounds rounded out; a pixel more each way covers the aliased
    // fill's conservative rounding.
    let b = facts.bounds;
    let (l, t) = ((b.left().floor() as i64 - 1).max(0), (b.top().floor() as i64 - 1).max(0));
    let (r, bt) = ((b.right().ceil() as i64 + 1).min(w as i64), (b.bottom().ceil() as i64 + 1).min(h as i64));
    if w <= 0 || h <= 0 || l >= r || t >= bt {
        return None;
    }
    let window = IntRect::from_ltrb(l as i32, t as i32, r as i32, bt as i32)?;
    let mut target = target::Target::window(w, h, window, true);
    draw(path, facts, rule, false, anti_alias, clip, false, &mut target);
    let masked = target.masked.take().unwrap_or_default();
    target.data.iter().any(|&a| a != 0).then(|| PathCoverage {
        left: window.left(),
        top: window.top(),
        width: window.width() as i32,
        height: window.height() as i32,
        alpha: target.data,
        masked,
    })
}

/// Every write a hairline of `path` makes on a `width` x `height` device (`SkScan::AntiHairPath`,
/// `SkScan::HairPath` and their square and round cap forms, as `SkDraw::drawPath` picks them for a stroke of width 0),
/// in the order Skia's blitter gets them, with the call each came through. `clip` is the device clip's bounds;
/// `aa_clip` is set when the clip is antialiased, and says whether it covers a rectangle fully
/// (`SkAAClip::quickContains`). Also returns whether the blitter went through the antialiased clip's
/// `SkAAClipBlitter`: Skia leaves it out when the clip holds everything the hairline can reach.
pub(crate) fn hairline_writes(
    path: &SkPath,
    cap: tiny_skia::LineCap,
    anti_alias: bool,
    width: u32,
    height: u32,
    clip: IntRect,
    aa_clip: Option<&dyn Fn(IntRect) -> bool>,
) -> (Vec<target::Write>, bool) {
    let (w, h) = (width.max(1).min(i32::MAX as u32) as i32, height.max(1).min(i32::MAX as u32) as i32);
    let mut t = target::Target::log_only(w, h);
    let bounds = hair::IRect { l: clip.left(), t: clip.top(), r: clip.right(), b: clip.bottom() };
    let contains = |r: hair::IRect| match (aa_clip, IntRect::from_ltrb(r.l, r.t, r.r, r.b)) {
        (Some(f), Some(r)) => f(r),
        _ => false,
    };
    let rclip = match aa_clip {
        None => hair::HairClip::Rect(bounds),
        Some(_) => hair::HairClip::Aa { bounds, quick_contains: &contains },
    };
    let wrapped = hair::hair_path(path, cap, anti_alias, &rclip, &mut t);
    (t.log.take().unwrap_or_default(), wrapped)
}
