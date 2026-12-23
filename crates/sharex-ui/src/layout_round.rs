//! Avalonia's layout rounding, for lengths a view authors in GPUI at the window's scale.
//!
//! Avalonia rounds each element on its own (`LayoutHelper`): a margin, padding or spacing to the nearest device pixel
//! with halves to even, and a desired size up to whole device pixels. GPUI rounds every authored length to whole
//! device pixels too, but halves toward zero. At 100% the two agree; at 125% and 150% they don't: a 1px `Separator` is
//! 2 device pixels in the reference and 1 in GPUI, a `Margin="0,1"` is 2 + 2 at 150% and 1 + 1, so a list of them
//! drifts by a pixel a row (#1080). A length given as one of these is a whole number of device pixels, which GPUI
//! keeps as it is.

/// `LayoutHelper.RoundLayoutValue`: a margin, padding or spacing of `value` logical pixels at `scale`, to the nearest
/// device pixel, halves to even (.NET `Math.Round`).
pub fn round(value: f32, scale: f32) -> f32 {
    (value * scale).round_ties_even() / scale
}

/// `LayoutHelper.RoundLayoutValueUp`: a desired size of `value` logical pixels at `scale`, up to whole device pixels.
/// At 100% that is a plain ceiling. At other scales a size that is a whole number of device pixels stays: Avalonia
/// cuts its doubles to 8 decimal places for that (`RoundTo8Digits`), which is finer than an `f32` holds, so this lets
/// the `f32` noise of the multiplication and of summed lengths (up to 1e-3 of a device pixel) through.
pub fn round_up(value: f32, scale: f32) -> f32 {
    if scale == 1.0 {
        return value.ceil();
    }
    let device = value * scale;
    let whole = device.round();
    let device = if (device - whole).abs() < 1e-3 { whole } else { device.ceil() };
    device / scale
}

/// `Layoutable.ArrangeCore` with layout rounding: Avalonia rounds a child's origin, its layout slot's start plus its
/// margin, to the nearest device pixel (halves to even) relative to the parent, not the margin on its own. So the margin
/// a child gets depends on where its slot starts: at 125% a 6px margin (7.5 device pixels) is 8 from a slot at 0 and 7
/// from a slot at 71 (#1087). `start` is the slot's start in logical pixels, a whole number of device pixels (the sizes
/// before it are rounded up); the result is the margin to author, a whole number of device pixels.
pub fn margin_at(start: f32, margin: f32, scale: f32) -> f32 {
    let start = (start * scale).round();
    ((start + margin * scale).round_ties_even() - start) / scale
}

/// The gaps Avalonia leaves between the children of a `StackPanel` (or the rows of a `Grid`) with `Spacing`: each
/// child's slot starts at the sum of the sizes before it and the spacings, unrounded, and the child's origin is then
/// rounded (halves to even), so at 125% a 10px spacing (12.5 device pixels) after a 25 pixel row is 13, not 12 (#1087).
/// `sizes` are the children's heights (or widths) in logical pixels, each a whole number of device pixels (Avalonia
/// rounds desired sizes up). Returns the gap to author before each child after the first, and the panel's extent: its
/// desired size, rounded up, which can be a device pixel more than the children and the gaps.
pub fn stack(sizes: &[f32], spacing: f32, scale: f32) -> (Vec<f32>, f32) {
    offsets(sizes, spacing, scale, false)
}

/// [`stack`] for the `Auto` columns (or rows) of a `Grid` with `ColumnSpacing`: the same, but `Grid` adds each track to
/// the offset before the spacing (`FinalOffset + SizeCache + spacing`), where `StackPanel` adds the size and the spacing
/// together first, and their noise decides different halves: widths 108, 156 and 43 at 125% with 6 between put the
/// fourth column at 329 device pixels in a `Grid`, 330 in a `StackPanel` (#1116).
pub fn grid_columns(sizes: &[f32], spacing: f32, scale: f32) -> (Vec<f32>, f32) {
    offsets(sizes, spacing, scale, true)
}

fn offsets(sizes: &[f32], spacing: f32, scale: f32, grid: bool) -> (Vec<f32>, f32) {
    // As Avalonia holds them: each rounded size in logical pixels and the spacing added up in `double`s, so their noise
    // decides an exact half (115.2 + 6 + 96 + 6 + 34.4 + 6 is 263.59999999999997, 329.49999999999994 device pixels at
    // 125%, which rounds to 329 where the device pixel sum 329.5 would go to 330).
    let s = f64::from(scale);
    let device: Vec<f64> = sizes.iter().map(|v| (f64::from(*v) * s).round()).collect();
    let spacing = f64::from(spacing);
    let mut gaps = Vec::new();
    let (mut offset, mut end) = (0.0_f64, 0.0_f64);
    for (i, size) in device.iter().enumerate() {
        if i > 0 {
            offset = if grid { (offset + device[i - 1] / s) + spacing } else { offset + (device[i - 1] / s + spacing) };
            let origin = (offset * s).round_ties_even();
            gaps.push(((origin - end) / s) as f32);
            end = origin;
        }
        end += size;
    }
    let raw = device.last().map_or(0.0, |last| (offset + last / s) * s);
    let whole = raw.round();
    let extent = if (raw - whole).abs() < 1e-3 { whole } else { raw.ceil() };
    (gaps, (extent.max(end) / s) as f32)
}

/// The sizes Avalonia's `Grid` gives its `Auto` and fixed rows (or columns) when it is arranged `available` long, the
/// spacings left out (`Grid.SetFinalSizeMaxDiscrepancy` with layout rounding). It rounds each track to the nearest
/// device pixel, and when they then come to less than `available` it hands out the rest a device pixel at a time, one
/// per track at most, the tracks rounded down the most first and in order among equals. So a `Grid` stretched taller
/// than its rows, as a panel beside a taller one is, makes its first rows a device pixel taller each: the Color picker's
/// right panel is 4px shorter than its left one at 100%, and its first four rows are 63px, its last 62 (#1087). Tracks
/// never shrink: an `Auto` track is never less than its content, which is what `sizes` are, in logical pixels.
pub fn grid_tracks(sizes: &[f32], available: f32, scale: f32) -> Vec<f32> {
    let exact: Vec<f64> = sizes.iter().map(|s| f64::from(*s) * f64::from(scale)).collect();
    let mut device: Vec<f64> = exact.iter().map(|s| s.round_ties_even()).collect();
    let available = f64::from(available) * f64::from(scale);
    let mut total: f64 = device.iter().sum();
    // Avalonia's `MathUtilities.AreClose`, on device pixels: the f32 noise of the lengths is far below a pixel.
    let close = |a: f64, b: f64| (a - b).abs() < 1e-3;
    if total < available && !close(total, available) {
        let mut order: Vec<usize> = (0..device.len()).collect();
        // A stable sort, as .NET's insertion sort is for the few tracks a grid has.
        // Lengths already on device pixels carry `f32` noise, which is no rounding error: ties stay in order.
        let error = |i: usize| if close(device[i], exact[i]) { 0.0 } else { device[i] - exact[i] };
        order.sort_by(|a, b| error(*a).total_cmp(&error(*b)));
        for i in order {
            if total >= available || close(total, available) {
                break;
            }
            device[i] += 1.0;
            total += 1.0;
        }
    }
    device.iter().map(|d| (*d / f64::from(scale)) as f32).collect()
}

/// Where a `Grid` of an `Auto` column and a `*` one (`ColumnDefinitions="Auto,*"`) puts the star column, in logical
/// pixels from the grid's start, each a whole number of device pixels. See [`auto_star`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoStar {
    /// Where a child of the star column starts (its slot's start, rounded as `ArrangeCore` rounds an origin).
    pub start: f32,
    /// How wide a stretched child of the star column is.
    pub width: f32,
    /// How wide a stretched child spanning both columns is (`Grid.ColumnSpan = 2`).
    pub span: f32,
}

/// The star column of a `Grid` with `ColumnDefinitions="Auto,*"` and `ColumnSpacing` `spacing`, arranged `available`
/// wide, its `Auto` column `auto` wide (its widest child, a whole number of device pixels), as Avalonia 12 arranges it
/// with layout rounding (`Grid.SetFinalSize`, then `Layoutable.ArrangeCore`). The grid hands its columns `available` less
/// the spacing and rounds each to the nearest device pixel; when they then miss that length it moves a device pixel at
/// a time, from the column rounded up the most (when over) or down the most (when under), and so when the spacing
/// leaves half a device pixel (10px at 125% in a dialog an even number of device pixels wide) the star column comes out
/// half a pixel short or long by which way it first rounded, and its child's origin, rounded on its own, doesn't make
/// up for it: at 125% in a 560 device pixel form the star column ends at 559 after a label column an even number of
/// device pixels wide and at 561 after an odd one, where a flex row ends at 560 (#1407). At 100% and 150% the spacing
/// is whole device pixels and the column ends at `available`.
pub fn auto_star(auto: f32, spacing: f32, available: f32, scale: f32) -> AutoStar {
    let s = f64::from(scale);
    // The lengths as Avalonia holds them: device pixels over the scale, in doubles.
    let auto = (f64::from(auto) * s).round() / s;
    let available = (f64::from(available) * s).round() / s;
    let spacing = f64::from(spacing);
    let final_size = available - spacing;
    let star = (final_size - auto).max(0.0);
    // `LayoutHelper.RoundLayoutValue`: .NET's `Math.Round`, halves to even.
    let round = |v: f64| (v * s).round_ties_even() / s;
    let mut sizes = [round(auto), round(star)];
    let errors = [sizes[0] - auto, sizes[1] - star];
    // A track never shrinks under its content: the `Auto` column under its widest child, the star one under nothing
    // here (a form's controls ask for far less than the room it has).
    let mins = [auto, 0.0];
    let total = sizes[0] + sizes[1];
    if !are_close(total, final_size) {
        // `RoundingErrorIndexComparer`: rounding errors ascending.
        let mut order = [0usize, 1];
        order.sort_by(|a, b| errors[*a].total_cmp(&errors[*b]));
        let step = 1.0 / s;
        let mut sum = total;
        if total > final_size {
            for &i in order.iter().rev() {
                if !(sum > final_size && !are_close(sum, final_size)) {
                    break;
                }
                let v = (sizes[i] - step).max(mins[i]);
                if v < sizes[i] {
                    sum -= step;
                }
                sizes[i] = v;
            }
        } else {
            for &i in order.iter() {
                if !(sum < final_size && !are_close(sum, final_size)) {
                    break;
                }
                let v = (sizes[i] + step).max(mins[i]);
                if v > sizes[i] {
                    sum += step;
                }
                sizes[i] = v;
            }
        }
    }
    // `FinalOffset`: the column before and the spacing; the child's origin rounded, its stretched size rounded up.
    let offset = sizes[0] + spacing;
    let start = round(offset);
    let up = |v: f64| ((v * 1e8).trunc() / 1e8 * s).ceil() / s;
    // `GetFinalSizeForRange` adds from the last column back, each with the spacing, from minus one spacing.
    let span = ((-spacing + spacing + sizes[1]) + spacing) + sizes[0];
    AutoStar { start: start as f32, width: up(sizes[1]) as f32, span: up(span) as f32 }
}

/// `MathUtilities.AreClose`: equal within a few `double` epsilons of their size.
fn are_close(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let eps = (a.abs() + b.abs() + 10.0) * f64::EPSILON;
    let delta = a - b;
    -eps < delta && eps > delta
}

/// The sizes of a row's or column's children as GPUI laid them out on the last frame, for the [`stack`] gaps between
/// them where a child's size depends on its content (a button's text). Keep one in the view, put a [`Measured::probe`]
/// in each child and author the gaps from [`Measured::gaps`]: a child's size doesn't depend on the gaps, so the second
/// frame has them right, and the probes ask for it.
#[derive(Clone, Default)]
pub struct Measured(std::rc::Rc<std::cell::RefCell<Vec<f32>>>);

impl Measured {
    /// The gaps before children 1 to `count - 1`, [`stack`]'s for the sizes measured last frame; `spacing` itself until
    /// every child has been measured.
    pub fn gaps(&self, count: usize, spacing: f32, scale: f32) -> Vec<f32> {
        self.known(count).map_or_else(|| vec![spacing; count.saturating_sub(1)], |sizes| stack(&sizes, spacing, scale).0)
    }

    /// The sizes of children 0 to `count - 1`, once every one of them has been measured.
    fn known(&self, count: usize) -> Option<Vec<f32>> {
        // Sizes of children past `count` are stale: a later frame with more children measures them again.
        self.0.borrow_mut().truncate(count);
        self.0.borrow().get(..count).filter(|sizes| sizes.iter().all(|s| *s >= 0.0)).map(<[f32]>::to_vec)
    }

    /// The rows of a `Grid` of `Auto` rows with `spacing` for the sizes measured last frame: each row's track (its
    /// child's size, or a device pixel more), the gaps before rows 1 to `count - 1`, and what the panel's extent leaves
    /// after the last row (a device pixel, nothing, or a pixel less when the last row runs past it). The `Grid` is
    /// arranged as long as its desired size, which is rounded up, so when the spacings leave half a device pixel (10px at
    /// 125% between an odd number of rows) [`grid_tracks`] hands it to the first row: the Image combiner's Layout
    /// heading row is 26 device pixels for its 25 pixel heading at 125%, and the rows after it start a pixel lower
    /// (#1087). `None` until every row has been measured.
    #[allow(clippy::type_complexity)]
    fn grid_rows(&self, count: usize, spacing: f32, scale: f32) -> Option<(Vec<f32>, Vec<f32>, Vec<f32>, f32)> {
        let sizes = self.known(count)?;
        let (_, extent) = stack(&sizes, spacing, scale);
        let spacings = count.saturating_sub(1) as f32 * spacing;
        let tracks = grid_tracks(&sizes, extent - spacings, scale);
        let (gaps, _) = stack(&tracks, spacing, scale);
        let end = tracks.iter().sum::<f32>() + gaps.iter().sum::<f32>();
        let trailing = ((extent - end) * scale).round() / scale;
        Some((sizes, tracks, gaps, trailing))
    }

    /// The rows of a `Grid` (`RowDefinitions` all `Auto`, `RowSpacing` `spacing`) with the gaps Avalonia leaves, each
    /// child in a wrapper with its gap above and a probe. A row a device pixel taller than its child (see
    /// [`Measured::grid_rows`]) centres it, as a `VerticalAlignment="Center"` child is; the rows that hold one have
    /// it. The wrappers stretch their child across the column unless `align_start` (the column's `items_start`). A hidden
    /// row that keeps its spacing is an empty child.
    pub fn column(&self, children: Vec<gpui::AnyElement>, spacing: f32, align_start: bool, scale: f32) -> Vec<gpui::AnyElement> {
        use gpui::{IntoElement, ParentElement, Styled};
        let count = children.len();
        let rows = self.grid_rows(count, spacing, scale);
        children
            .into_iter()
            .enumerate()
            .map(|(i, child)| {
                let inner = gpui::div().relative().flex().flex_col();
                let inner = if align_start { inner.items_start() } else { inner };
                let mut inner = inner.child(child).child(self.probe(i, false));
                let mut wrapper = gpui::div().flex().flex_col();
                if align_start {
                    wrapper = wrapper.items_start();
                }
                match &rows {
                    Some((sizes, tracks, gaps, trailing)) => {
                        let gap = if i == 0 { 0.0 } else { gaps[i - 1] };
                        wrapper = wrapper.mt(gpui::px(gap));
                        // Only a row the Grid made taller gets a height of its own (never at 100%), at least the
                        // track, so a child that grew since it was measured isn't cut until the probe's next frame.
                        if (tracks[i] - sizes[i]) * scale > 0.5 {
                            inner = inner.mt(gpui::px(center(tracks[i], sizes[i], scale)));
                            wrapper = wrapper.min_h(gpui::px(tracks[i]));
                        }
                        // The panel's extent: its last device pixel, if any, after the last row.
                        if i + 1 == count {
                            wrapper = wrapper.mb(gpui::px(*trailing));
                        }
                    }
                    None => {
                        if i > 0 {
                            wrapper = wrapper.mt(gpui::px(spacing));
                        }
                    }
                }
                wrapper.child(inner).into_any_element()
            })
            .collect()
    }

    /// The children of a horizontal `StackPanel` with `Spacing`, or of a `Grid` of `Auto` columns with `ColumnSpacing`
    /// `spacing` (`Border.docked-top-toolbar > Grid`), with the gaps Avalonia leaves ([`Measured::gaps`]), each child in a
    /// wrapper with its gap before it and a probe of its width. At 125% a 6px spacing is 7.5 device pixels: after a
    /// button 104 device pixels wide Avalonia starts the next column at 111.5, rounded to 112, where a flex `gap(6)`
    /// leaves 7, so every button after the first sat a pixel or two left (#1116).
    pub fn row(&self, children: Vec<gpui::AnyElement>, spacing: f32, scale: f32) -> Vec<gpui::AnyElement> {
        use gpui::{IntoElement, ParentElement, Styled};
        let count = children.len();
        let gaps = self.known(count).map_or_else(|| vec![spacing; count.saturating_sub(1)], |sizes| grid_columns(&sizes, spacing, scale).0);
        children
            .into_iter()
            .enumerate()
            .map(|(i, child)| {
                let gap = if i == 0 { 0.0 } else { gaps[i - 1] };
                gpui::div().relative().flex_none().flex().ml(gpui::px(gap)).child(child).child(self.probe(i, true)).into_any_element()
            })
            .collect()
    }

    /// Child `index`'s size as measured last frame, if it has been.
    pub fn size(&self, index: usize) -> Option<f32> {
        self.0.borrow().get(index).copied().filter(|s| *s >= 0.0)
    }

    /// Gives child `index` a known size instead of a measured one (a fixed column), so it needs no probe.
    pub fn set(&self, index: usize, size: f32) {
        let mut sizes = self.0.borrow_mut();
        if sizes.len() <= index {
            sizes.resize(index + 1, -1.0);
        }
        sizes[index] = size;
    }

    /// Records child `index`'s width (`horizontal`) or height each frame and asks for the next frame when it changed
    /// (not at 100%, where the gaps are whole pixels whatever the sizes). It fills the child's padding box, so the child
    /// must be `relative` and have no border along the measured axis, or the same on both sides. A child's size must not
    /// depend on the gaps (give a row's children `flex_none`), or the frames would not settle.
    pub fn probe(&self, index: usize, horizontal: bool) -> impl gpui::IntoElement {
        use gpui::Styled;
        let store = self.clone();
        gpui::canvas(
            move |bounds, window, _| {
                let size = f32::from(if horizontal { bounds.size.width } else { bounds.size.height });
                if store.size(index).is_none_or(|known| (known - size).abs() > 1e-3) {
                    store.set(index, size);
                    if window.scale_factor() != 1.0 {
                        window.on_next_frame(|window, _| window.refresh());
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// Where `ContentPresenter` puts content `child` long when it centres it in a box `outer` long with `inset` (its padding
/// and border, each already rounded) on both sides, from the box's edge: it rounds the middle of the whole presenter
/// (`child + 2 * inset`) in `outer`, then takes the inset off, so the inset doesn't shift the half. At 125% a 17 device
/// pixel icon in a 50 pixel button with no padding and a 1 pixel border is 17 from the edge, where centring it in the
/// 48 inside the border gives 16 (#1116). All lengths in logical pixels, whole device pixels at `scale`.
pub fn content_offset(outer: f32, child: f32, inset: f32, scale: f32) -> f32 {
    center(outer, child + 2.0 * inset, scale) + inset
}

/// Where a child `child` long goes when centred in `space` (`VerticalAlignment.Center` and the like), both whole device
/// pixels at `scale`, as `Layoutable.ArrangeCore` places it: half the difference in logical pixels, rounded to the
/// nearest device pixel, halves to even. Avalonia does that in `double`s on lengths it has already rounded (`device /
/// scale`), and their noise decides an exact half: at 150% a 26 device pixel line in 39 is (26 - 17.333333333333332) / 2
/// = 4.333333333333334, which is 6.500000000000001 device pixels and goes to 7, while 24 in 26 is 0.999999999999999 and
/// goes to 1. This repeats that arithmetic. GPUI's flex centring rounds its own way, a pixel off in such cases.
pub fn center(space: f32, child: f32, scale: f32) -> f32 {
    let s = f64::from(scale);
    let logical = |v: f32| (f64::from(v) * s).round() / s;
    let offset = (logical(space) - logical(child)) / 2.0;
    ((offset * s).round_ties_even() / s) as f32
}

/// GPUI's rounding of an authored length to device pixels (`round_to_device_pixel`: half toward zero).
pub(crate) fn device_px(logical: f32, scale: f32) -> f32 {
    let v = logical * scale;
    (v.abs() - 0.5).ceil().copysign(v)
}

/// A `scaled_border(logical)` in device pixels ([`crate::border::width_at`]).
pub(crate) fn device_stroke(logical: f32, scale: f32) -> f32 {
    if logical == 0.0 { 0.0 } else { (crate::border::width_at(logical.max(0.0), scale) * scale).round() }
}

#[cfg(test)]
mod tests {
    use super::{auto_star, center, content_offset, grid_columns, grid_tracks, margin_at, round, round_up, stack, AutoStar, Measured};

    #[test]
    fn a_star_column_misses_a_half_pixel_by_how_it_rounded() {
        let dp = |a: AutoStar, s: f32| ((a.start * s).round(), (a.width * s).round(), (a.span * s).round());
        // A filter's form at 125%: 480 wide less 2 x 16 is 560 device pixels, ColumnSpacing 10 (12.5). After a label
        // column of 60 device pixels the star column starts at 72 and is 487 wide, ending at 559; after 61 it starts at
        // 74 and is 487 wide, ending at 561 (C#'s Gaussian Blur and Brightness/Contrast, #1407). A row spanning both
        // columns is the columns and the spacing rounded up: 560 and 561.
        assert_eq!(dp(auto_star(60.0 / 1.25, 10.0, 448.0, 1.25), 1.25), (72.0, 487.0, 560.0));
        assert_eq!(dp(auto_star(61.0 / 1.25, 10.0, 448.0, 1.25), 1.25), (74.0, 487.0, 561.0));
        // A 420 wide dialog (485 device pixels) ends at its padding whatever the label.
        for label in 40..160 {
            let a = auto_star(label as f32 / 1.25, 10.0, 388.0, 1.25);
            assert_eq!(((a.start + a.width) * 1.25).round(), 485.0, "label {label}");
        }
        // At 100% and 150% the spacing is whole device pixels: the column ends at the form's end.
        assert_eq!(auto_star(48.0, 10.0, 448.0, 1.0), AutoStar { start: 58.0, width: 390.0, span: 448.0 });
        assert_eq!(dp(auto_star(61.0 / 1.5, 10.0, 448.0, 1.5), 1.5), (76.0, 596.0, 672.0));
    }

    #[test]
    fn a_grid_hands_its_half_pixel_to_the_first_row() {
        let dp = |v: &[f32], scale: f32| v.iter().map(|v| (v * scale * 1000.0).round() / 1000.0).collect::<Vec<_>>();
        // The Image combiner's Layout panel at 125%, as measured on the reference (#1087): a 25 device pixel heading,
        // a 40 pixel row and two of 50, RowSpacing 10 (12.5). The Grid is 203 high (202.5 rounded up), so the heading's
        // row gets the half pixel as a whole one: rows at 0, 38, 91 and 154, the last running a pixel past the panel.
        let m = super::Measured::default();
        for (i, size) in [25.0, 40.0, 50.0, 50.0].iter().enumerate() {
            m.set(i, size / 1.25);
        }
        let (_, tracks, gaps, trailing) = m.grid_rows(4, 10.0, 1.25).unwrap();
        assert_eq!(dp(&tracks, 1.25), vec![26.0, 40.0, 50.0, 50.0]);
        assert_eq!(dp(&gaps, 1.25), vec![12.0, 13.0, 13.0]);
        assert_eq!(dp(&[trailing], 1.25), vec![-1.0]);
        // At 100% nothing moves.
        let m = super::Measured::default();
        for (i, size) in [20.0, 32.0, 40.0, 40.0].iter().enumerate() {
            m.set(i, *size);
        }
        assert_eq!(m.grid_rows(4, 10.0, 1.0).unwrap(), (vec![20.0, 32.0, 40.0, 40.0], vec![20.0, 32.0, 40.0, 40.0], vec![10.0; 3], 0.0));
    }

    #[test]
    fn a_stretched_grid_gives_its_first_rows_a_pixel_each() {
        let device = |sizes: Vec<f32>, scale: f32| sizes.iter().map(|s| (s * scale * 1000.0).round() / 1000.0).collect::<Vec<_>>();
        // The Color picker's right panel, as measured on the reference: five 62px rows (label, 4, box) with RowSpacing 9
        // in a panel the left one stretches 4px taller: the first four rows get a pixel each.
        assert_eq!(grid_tracks(&[62.0; 5], 350.0 - 36.0, 1.0), vec![63.0, 63.0, 63.0, 63.0, 62.0]);
        // At 125% 77 device pixel rows in 393 (438 less four 11.25 spacings): 8 over, one each, 78.
        assert_eq!(device(grid_tracks(&[77.0 / 1.25; 5], (438.0 - 45.0) / 1.25, 1.25), 1.25), vec![78.0; 5]);
        // At 150% 92 in 471: 93 each.
        assert_eq!(device(grid_tracks(&[92.0 / 1.5; 5], (525.0 - 54.0) / 1.5, 1.5), 1.5), vec![93.0; 5]);
        // A grid as long as its rows, or shorter, keeps them.
        assert_eq!(grid_tracks(&[18.0, 40.0], 58.0, 1.0), vec![18.0, 40.0]);
        assert_eq!(grid_tracks(&[18.0, 40.0], 50.0, 1.0), vec![18.0, 40.0]);
        // Lengths already on device pixels tie whatever their f32 noise: 41 and 25 device pixels at 125%, one over, the
        // first gets it.
        assert_eq!(device(grid_tracks(&[41.0 / 1.25, 25.0 / 1.25], 67.0 / 1.25, 1.25), 1.25), vec![42.0, 25.0]);
        // Rounded down the most goes first: 20.2 rounds to 20, 10.4 to 10, 30.6 up to 31; the one pixel left goes to 10.4's.
        assert_eq!(grid_tracks(&[20.2, 10.4, 30.6], 62.0, 1.0), vec![20.0, 11.0, 31.0]);
    }

    #[test]
    fn a_margin_rounds_with_its_slot_start() {
        // Image history at 125% (#1087): the list's 6px margin, 7.5 device pixels, is 8 on the left (slot at 0) and 7
        // at the top (slot at 71, after the 71px toolbar). At 150% 9 from 86.
        assert_eq!(margin_at(0.0, 6.0, 1.25) * 1.25, 8.0);
        assert!((margin_at(71.0 / 1.25, 6.0, 1.25) * 1.25 - 7.0).abs() < 1e-4);
        assert!((margin_at(86.0 / 1.5, 6.0, 1.5) * 1.5 - 9.0).abs() < 1e-4);
        assert_eq!(margin_at(57.0, 6.0, 1.0), 6.0);
    }

    #[test]
    fn stack_spacing_rounds_the_offsets_not_the_gaps() {
        let device = |(gaps, extent): (Vec<f32>, f32), scale: f32| (gaps.iter().map(|g| (g * scale * 1000.0).round() / 1000.0).collect::<Vec<_>>(), (extent * scale * 1000.0).round() / 1000.0);
        // The Image converter's Output panel at 125%: a 25 device pixel heading, then a 50 pixel row, with Spacing 10:
        // the row at 37.5 -> 38, the next at 100.5 -> 100 (measured on the reference).
        assert_eq!(device(stack(&[20.0, 40.0, 40.0], 10.0, 1.25), 1.25), (vec![13.0, 12.0], 150.0));
        // An Image history card at 150%: a 26 pixel name, Spacing 3 (4.5), a 225 pixel thumbnail: the thumbnail at 30.5
        // -> 30, and the panel 255.5 -> 256 high.
        assert_eq!(device(stack(&[26.0 / 1.5, 150.0], 3.0, 1.5), 1.5), (vec![4.0], 256.0));
        // The order counts: with the name under the thumbnail the name is at 225 + 4.5 -> 230, a gap of 5.
        assert_eq!(device(stack(&[150.0, 26.0 / 1.5], 3.0, 1.5), 1.5), (vec![5.0], 256.0));
        // At 100% nothing changes.
        assert_eq!(stack(&[18.0, 150.0], 3.0, 1.0), (vec![3.0], 171.0));
    }

    #[test]
    fn grid_columns_add_each_track_before_the_spacing() {
        let dev = |v: Vec<f32>| v.iter().map(|g| (g * 1.25 * 1000.0).round() / 1000.0).collect::<Vec<_>>();
        // A docked toolbar at 125% (`Grid ColumnSpacing="6"`, 7.5 device pixels): buttons 104 and 109 device pixels wide,
        // then two 34px square buttons (43). Columns at 111.5 -> 112, 228 and 278.5 -> 278: gaps 8, 7, 7, where a flex
        // `gap(6)` gives 7 each time.
        let w = |d: [f32; 4]| d.map(|v| v / 1.25);
        assert_eq!(dev(grid_columns(&w([104.0, 109.0, 43.0, 43.0]), 6.0, 1.25).0), vec![8.0, 7.0, 7.0]);
        // Widths 108, 156, 43: a `Grid` adds (offset + width) + spacing, 263.59999999999997 logical pixels, so the fourth
        // column is at 329.49999999999994 -> 329; a `StackPanel` adds offset + (width + spacing), 263.6, 329.5 -> 330.
        assert_eq!(dev(grid_columns(&w([108.0, 156.0, 43.0, 43.0]), 6.0, 1.25).0), vec![8.0, 7.0, 7.0]);
        assert_eq!(dev(stack(&w([108.0, 156.0, 43.0, 43.0]), 6.0, 1.25).0), vec![8.0, 7.0, 8.0]);
        // Until every child is measured, Measured::gaps gives the spacing as it is.
        assert_eq!(Measured::default().gaps(3, 6.0, 1.25), vec![6.0, 6.0]);
    }

    #[test]
    fn content_is_centred_with_its_inset() {
        // OCR's 40px icon buttons at 125% (Padding 0, a 1px border): the 17 device pixel icon is 17 from the edge, where
        // centring it inside the border gives 1 + 15.
        assert_eq!((content_offset(40.0, 17.0 / 1.25, 0.8, 1.25) * 1.25).round(), 17.0);
        assert_eq!(((0.8 + center(40.0 - 1.6, 17.0 / 1.25, 1.25)) * 1.25).round(), 16.0);
        // A 40px tool button's 13px icon (padding 6 -> 8, border 1) is 17 down at 125%, 20 at 150% and 13 at 100%.
        assert_eq!((content_offset(40.0, 17.0 / 1.25, 7.2, 1.25) * 1.25).round(), 17.0);
        assert_eq!((content_offset(40.0, 20.0 / 1.5, 22.0 / 3.0, 1.5) * 1.5).round(), 20.0);
        assert_eq!(content_offset(40.0, 13.0, 7.0, 1.0), 13.0);
    }

    #[test]
    fn centring_follows_avalonias_double_arithmetic() {
        let dp = |v: f32, s: f32| (v * s).round();
        // A navigation button's content at 150%, as measured on the reference: the 26 device pixel line in 39 goes to 7
        // (6.500000000000001), the 16px icon (24) in that line's 26 to 1 (0.999999999999999), and a 14px chevron (21)
        // to 2 (2.499999999999999).
        assert_eq!(dp(center(26.0, 26.0 / 1.5, 1.5), 1.5), 7.0);
        assert_eq!(dp(center(26.0 / 1.5, 16.0, 1.5), 1.5), 1.0);
        assert_eq!(dp(center(26.0 / 1.5, 14.0, 1.5), 1.5), 2.0);
        // At 125%: 22 in 34 to 6 (5.999999999999999), 20 in 22 to 1; at 100% whole offsets stay.
        assert_eq!(dp(center(34.0 / 1.25, 22.0 / 1.25, 1.25), 1.25), 6.0);
        assert_eq!(dp(center(22.0 / 1.25, 16.0, 1.25), 1.25), 1.0);
        assert_eq!(center(26.0, 18.0, 1.0), 4.0);
        // An exact half still goes to even: 3 in 6 at 100% is 1.5, to 2; 3 in 8 is 2.5, to 2.
        assert_eq!(center(6.0, 3.0, 1.0), 2.0);
        assert_eq!(center(8.0, 3.0, 1.0), 2.0);
    }

    #[test]
    fn margins_round_halves_to_even() {
        // 1px at 125% is 1.25 device pixels: 1. At 150% 1.5: 2. At 250% 2.5: 2.
        assert_eq!(round(1.0, 1.25) * 1.25, 1.0);
        assert_eq!(round(1.0, 1.5) * 1.5, 2.0);
        assert_eq!(round(1.0, 2.5) * 2.5, 2.0);
        // 2px at 125% is 2.5: 2. 9px at 150% is 13.5: 14.
        assert_eq!(round(2.0, 1.25) * 1.25, 2.0);
        assert_eq!(round(9.0, 1.5) * 1.5, 14.0);
        assert_eq!(round(5.0, 1.0), 5.0);
    }

    #[test]
    fn sizes_round_up_to_device_pixels() {
        // A 1px separator: 2 device pixels at 125% and 150%.
        assert_eq!(round_up(1.0, 1.25) * 1.25, 2.0);
        assert_eq!(round_up(1.0, 1.5) * 1.5, 2.0);
        // A 30px nav button at 125%: 37.5 up to 38. 32px at 150%: 48, which stays.
        assert_eq!(round_up(30.0, 1.25) * 1.25, 38.0);
        assert_eq!(round_up(32.0, 1.5) * 1.5, 48.0);
        // Segoe UI 13px's 17.29px line: 18 at 100%, 26 device pixels at 150%.
        assert_eq!(round_up(13.0 * 2724.0 / 2048.0, 1.0), 18.0);
        assert_eq!(round_up(13.0 * 2724.0 / 2048.0, 1.5) * 1.5, 26.0);
    }
}
