//! Scrolling capture (`ScrollingCaptureManager`): captures a window region, scrolls it and stitches each new frame
//! under the result until the region stops changing.
//!
//! The loop runs on the calling thread and blocks for the delays, so callers run it on a background thread. The
//! screen and the scrolling come through [`ScrollTarget`], which keeps the loop and the stitching testable without a
//! screen.

use crate::PixelRect;
use image::RgbaImage;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How the window is scrolled (`ScrollMethod`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollMethod {
    #[default]
    MouseWheel,
    DownArrow,
    PageDown,
    ScrollMessage,
}

/// How a capture ended (`ScrollingCaptureStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollingStatus {
    #[default]
    Failed,
    PartiallySuccessful,
    Successful,
}

/// `ScrollingCaptureOptions` that the loop reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollingOptions {
    pub start_delay: Duration,
    pub auto_scroll_top: bool,
    pub scroll_delay: Duration,
    pub scroll_method: ScrollMethod,
    pub scroll_amount: u32,
    pub auto_ignore_bottom_edge: bool,
}

impl Default for ScrollingOptions {
    fn default() -> Self {
        Self {
            start_delay: Duration::from_millis(300),
            auto_scroll_top: false,
            scroll_delay: Duration::from_millis(300),
            scroll_method: ScrollMethod::MouseWheel,
            scroll_amount: 2,
            auto_ignore_bottom_edge: true,
        }
    }
}

/// What the loop captures and scrolls.
pub trait ScrollTarget {
    /// Brings the window to the front (`WindowInfo.Activate`).
    fn activate(&mut self);
    /// Scrolls to the top: the Home key and `SB_TOP` (`AutoScrollTop`).
    fn scroll_to_top(&mut self);
    /// Scrolls down once with `method`, `amount` times where the method repeats.
    fn scroll(&mut self, method: ScrollMethod, amount: u32);
    /// Captures the region, without the cursor.
    fn capture(&mut self) -> Option<RgbaImage>;
}

/// The stitching state of one capture (`CombineImages` and the best match it remembers).
#[derive(Debug, Default)]
pub struct Stitcher {
    pub auto_ignore_bottom_edge: bool,
    pub status: ScrollingStatus,
    best_match_count: usize,
    best_match_index: usize,
    best_ignore_bottom_offset: usize,
}

fn row(image: &RgbaImage, y: usize, x: usize, len: usize) -> &[u8] {
    let stride = image.width() as usize * 4;
    let start = y * stride + x * 4;
    &image.as_raw()[start..start + len]
}

impl Stitcher {
    pub fn new(auto_ignore_bottom_edge: bool) -> Self {
        Self { auto_ignore_bottom_edge, ..Default::default() }
    }

    /// `CombineImages`: stitches `current` under `combined`, in place (the result can be hundreds of megabytes), and
    /// returns whether it did. When the frame cannot be stitched (no match, or a frame of another width or taller than
    /// the result), which ends the capture, `combined` stays as it is.
    pub fn combine(&mut self, combined: &mut Option<RgbaImage>, current: &RgbaImage) -> bool {
        let Some(result) = combined else {
            self.status = ScrollingStatus::Successful;
            *combined = Some(current.clone());
            return true;
        };
        // A display that changes size mid-capture gives a frame that cannot be stitched on.
        if current.width() != result.width() || current.height() > result.height() || current.height() == 0 {
            self.status = ScrollingStatus::Failed;
            return false;
        }
        let width = current.width() as usize;
        let current_height = current.height() as usize;
        let result_height = result.height() as usize;

        let mut match_count = 0usize;
        let mut match_index = 0usize;
        let match_limit = current_height / 2;

        let ignore_side_offset = ignore_side_offset(width);
        let compare_width = width - ignore_side_offset * 2;
        let compare_length = compare_width * 4;
        let result_row = |y: usize| row(result, y, ignore_side_offset, compare_length);
        let current_row = |y: usize| row(current, y, ignore_side_offset, compare_length);

        let ignore_bottom_offset_max = current_height / 3;
        let mut ignore_bottom_offset = 50.max(current_height / 10);

        if self.auto_ignore_bottom_edge {
            for i in 0..=ignore_bottom_offset_max {
                if result_row(result_height - 1 - i) != current_row(current_height - 1 - i) {
                    ignore_bottom_offset += i;
                    break;
                }
            }
            ignore_bottom_offset = ignore_bottom_offset.max(self.best_ignore_bottom_offset);
        }
        ignore_bottom_offset = ignore_bottom_offset.min(ignore_bottom_offset_max);

        let rect_bottom = result_height as isize - ignore_bottom_offset as isize - 1;

        let mut current_y = current_height as isize - 1;
        while current_y >= 0 && match_count < match_limit {
            let mut current_match_count = 0usize;
            let mut y = 0isize;
            while current_y - y >= 0 && rect_bottom - y >= 0 && current_match_count < match_limit {
                if result_row((rect_bottom - y) as usize) == current_row((current_y - y) as usize) {
                    current_match_count += 1;
                } else {
                    break;
                }
                y += 1;
            }
            if current_match_count > match_count {
                match_count = current_match_count;
                match_index = current_y as usize;
            }
            current_y -= 1;
        }

        // A page-sized step can leave only one line in common, entirely inside the
        // discarded bottom edge (#1793). A weak match above it can even shrink the
        // result. Require an exact suffix/prefix match with
        // visible detail so a blank margin alone cannot join unrelated frames.
        if match_count == 0 || match_index + 1 + ignore_bottom_offset >= current_height {
            for overlap in (8..=match_limit).rev() {
                let start = result_height - overlap;
                if (0..overlap).all(|y| result_row(start + y) == current_row(y))
                    && (1..overlap).any(|y| current_row(y) != current_row(0))
                {
                    match_count = overlap;
                    match_index = overlap - 1;
                    ignore_bottom_offset = 0;
                    break;
                }
            }
        }

        let mut best_guess = false;
        if match_count == 0 && self.best_match_count > 0 {
            match_count = self.best_match_count;
            match_index = self.best_match_index;
            ignore_bottom_offset = self.best_ignore_bottom_offset;
            best_guess = true;
        }

        if match_count > 0 {
            // The best match of an earlier, taller frame can be below this one.
            let match_height = current_height.saturating_sub(match_index + 1);
            if match_height > 0 {
                if match_count > self.best_match_count {
                    self.best_match_count = match_count;
                    self.best_match_index = match_index;
                    self.best_ignore_bottom_offset = ignore_bottom_offset;
                }
                let kept = result_height.saturating_sub(ignore_bottom_offset);
                let stride = width * 4;
                let mut data = combined.take().map_or_else(Vec::new, RgbaImage::into_raw);
                data.truncate(kept * stride);
                data.extend_from_slice(&current.as_raw()[(match_index + 1) * stride..(match_index + 1 + match_height) * stride]);
                *combined = RgbaImage::from_raw(width as u32, (kept + match_height) as u32, data);
                if best_guess {
                    self.status = ScrollingStatus::PartiallySuccessful;
                } else if self.status != ScrollingStatus::PartiallySuccessful {
                    self.status = ScrollingStatus::Successful;
                }
                return true;
            }
        }

        self.status = ScrollingStatus::Failed;
        false
    }
}

/// `SkiaImageHelpers.CompareImages`: same size and the same pixels.
pub fn images_equal(a: &RgbaImage, b: &RgbaImage) -> bool {
    a.dimensions() == b.dimensions() && a.as_raw() == b.as_raw()
}

/// The columns left out on each side of a row when rows are compared (`ignoreSideOffset` in `CombineImages`): the
/// edges of a scrolled view are often fixed (a scroll bar, a border).
fn ignore_side_offset(width: usize) -> usize {
    50.max(width / 20).min(width / 3)
}

/// Whether the view didn't scroll between `stitched` and `current` and only a caret moved in it, as when the Down arrow
/// moves the caret down a page that stays put until the caret leaves it (TextEdit on macOS turns the page by half a
/// view at a time, #1625). It takes both: at most an eighth of the rows changed, and at least a quarter of them are
/// unchanged and show the page standing still. Such a row is unchanged with the row above it, and its middle (the span
/// [`Stitcher::combine`] compares) differs from that row's: a row of background, or one that only crosses something
/// that runs down the whole view (a scroll bar track, a border, a margin of its own colour, a table's grid lines),
/// matches its neighbours at any offset and says nothing about whether the page moved, so a sparse page that did scroll
/// a little is stitched as in C#. A changed row may also change only a few pixels in its middle, as a caret's do (an
/// overlay scroll bar's knob still fading at the edge is left out): in TextEdit at 2x each of its rows changes 5
/// pixels, while a scrolled line of text changes many (17 in the middle of TextEdit's rows for a document of nearly
/// identical lines; measured, #1625), so a page beside a fixed side pane (a sidebar, a minimap) that did scroll is
/// stitched. A caret that changes more than 12 pixels in a row (a highlighted current line, a block caret, by estimate
/// TextEdit's caret at 3x) is taken for a scroll, and those frames are stitched as in C#. A fixed header and footer
/// holding text on a quarter of the view's rows over a page that scrolled by a few sparse rows would still pass;
/// nothing has been seen to do that. The eighth leaves room for a caret's old and new lines: in TextEdit at 2x, 52 of
/// 798 rows changed (measured, #1625). In a region shorter than about 16 caret heights a frame where the caret left one
/// line for another never qualifies.
fn only_the_caret_moved(stitched: &RgbaImage, current: &RgbaImage) -> bool {
    if stitched.dimensions() != current.dimensions() || current.width() == 0 {
        return false;
    }

    /// The pixels a caret's row may change, with room for a wider caret than TextEdit's 5 at 2x.
    const CARET_ROW_PIXELS: usize = 12;
    let width = current.width() as usize;
    let stride = width * 4;
    // At most a third on each side, so the middle is never empty.
    let side = ignore_side_offset(width);
    let middle = side * 4..(width - side) * 4;
    let height = current.height() as usize;
    let (max_changed, min_held) = (height / 8, height / 4);
    let (mut changed, mut held) = (0usize, 0usize);
    // The row above, when it was unchanged.
    let mut above: Option<&[u8]> = None;
    for (a, b) in stitched.as_raw().chunks_exact(stride).zip(current.as_raw().chunks_exact(stride)) {
        if a != b {
            changed += 1;
            let (a_mid, b_mid) = (&a[middle.clone()], &b[middle.clone()]);
            let pixels = a_mid.as_chunks::<4>().0.iter().zip(b_mid.as_chunks::<4>().0).filter(|(p, q)| p != q).count();
            if changed > max_changed || pixels > CARET_ROW_PIXELS {
                return false;
            }
            above = None;
            continue;
        }
        if above.is_some_and(|up| up[middle.clone()] != a[middle.clone()]) {
            held += 1;
        }
        above = Some(a);
    }
    held >= min_held
}

/// How many captures in a row may fail before the scrolling ends.
const MOST_FAILED_CAPTURES: u32 = 5;

/// `ScrollingCaptureManager.StartCapture`: activates the window, waits, optionally scrolls to the top, then captures,
/// scrolls and stitches until the view stays still after a recheck, a frame cannot be stitched or `stop` is set.
/// `on_frame` hears the result so far after each frame. Returns how it ended and the result.
pub fn run(
    target: &mut dyn ScrollTarget,
    options: &ScrollingOptions,
    stop: &AtomicBool,
    mut on_frame: impl FnMut(&RgbaImage),
) -> (ScrollingStatus, Option<RgbaImage>) {
    let mut stitcher = Stitcher::new(options.auto_ignore_bottom_edge);
    let mut result: Option<RgbaImage> = None;
    let mut confirming_end = false;
    let mut previous: Option<Rc<RgbaImage>> = None;
    // The last frame stitched on. With the Down arrow, a frame where only the caret moved adds nothing to the page; C#
    // stitches it all the same, and the moved caret breaks the match, so a part of the page was lost (#1625). The
    // other methods scroll the view on every step and are left as in C#.
    let mut stitched: Option<Rc<RgbaImage>> = None;
    let skip_caret_frames = options.scroll_method == ScrollMethod::DownArrow;
    let mut failed_captures = 0;

    target.activate();
    sleep_unless_stopped(options.start_delay, stop);

    if options.auto_scroll_top && !stop.load(Ordering::Relaxed) {
        target.scroll_to_top();
        sleep_unless_stopped(options.scroll_delay, stop);
    }

    while !stop.load(Ordering::Relaxed) {
        let last = target.capture().map(Rc::new);
        // A screen that can't be read any more never looks still: without this the window would be scrolled for ever.
        failed_captures = if last.is_some() { 0 } else { failed_captures + 1 };
        if failed_captures == MOST_FAILED_CAPTURES {
            break;
        }

        if let (Some(last), Some(previous)) = (&last, &previous)
            && images_equal(last, previous)
        {
            // A slow window can still show the previous frame. Recheck without
            // sending another scroll, which could skip a whole viewport.
            if confirming_end {
                break;
            }
            confirming_end = true;
            sleep_unless_stopped(options.scroll_delay.clamp(Duration::from_millis(50), Duration::from_millis(300)), stop);
            continue;
        }
        confirming_end = false;

        target.scroll(options.scroll_method, options.scroll_amount);

        let timer = Instant::now();

        if let Some(last) = &last {
            let unscrolled = skip_caret_frames && stitched.as_ref().is_some_and(|s| only_the_caret_moved(s, last));
            if !unscrolled {
                if !stitcher.combine(&mut result, last) {
                    break;
                }
                if let Some(result) = &result {
                    on_frame(result);
                }
                stitched = Some(Rc::clone(last));
            }
        }

        if stop.load(Ordering::Relaxed) {
            break;
        }

        if last.is_some() {
            previous = last;
        }

        if let Some(delay) = options.scroll_delay.checked_sub(timer.elapsed()) {
            sleep_unless_stopped(delay, stop);
        }
    }

    (stitcher.status, result)
}

/// Sleeps for `duration`, waking early once `stop` is set (C# finishes its `Task.Delay` first; stopping sooner only
/// makes Stop answer faster).
fn sleep_unless_stopped(duration: Duration, stop: &AtomicBool) {
    let end = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= end {
            break;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(20)));
    }
}

/// The screen region and window a scrolling capture works on.
#[derive(Clone, Copy, Debug)]
pub struct ScreenTarget {
    pub rect: PixelRect,
    /// The window's native handle (`WindowInfo.handle`).
    pub window: u64,
    /// `HDRScreenshotColorCorrection`: every capture is corrected on HDR displays ([`crate::correct_hdr`]).
    pub hdr: bool,
}

impl ScrollTarget for ScreenTarget {
    fn activate(&mut self) {
        crate::input::activate_window(self.window);
    }

    fn scroll_to_top(&mut self) {
        crate::input::send_key_press(crate::input::Key::Home);
        crate::input::send_scroll_message(self.window, crate::input::ScrollCommand::Top);
    }

    fn scroll(&mut self, method: ScrollMethod, amount: u32) {
        use crate::input::{send_key_press, send_mouse_wheel, send_scroll_message, Key, ScrollCommand};
        match method {
            ScrollMethod::MouseWheel => {
                send_mouse_wheel(-120 * amount as i32);
            }
            ScrollMethod::DownArrow => {
                for _ in 0..amount {
                    send_key_press(Key::Down);
                }
            }
            ScrollMethod::PageDown => {
                send_key_press(Key::PageDown);
            }
            ScrollMethod::ScrollMessage => {
                for _ in 0..amount {
                    send_scroll_message(self.window, ScrollCommand::LineDown);
                }
            }
        }
    }

    fn capture(&mut self) -> Option<RgbaImage> {
        match crate::capture_rect(self.rect) {
            Ok(mut image) => {
                if self.hdr {
                    crate::correct_hdr(&mut image, (self.rect.x, self.rect.y));
                }
                Some(image)
            }
            Err(e) => {
                log::warn!("scrolling capture: {e:#}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// `current` stitched under a copy of `result`.
    fn combined(s: &mut Stitcher, result: Option<&RgbaImage>, current: &RgbaImage) -> Option<RgbaImage> {
        let mut out = result.cloned();
        let done = s.combine(&mut out, current);
        assert!(done || out.as_ref() == result, "a frame that cannot be stitched leaves the result as it was");
        done.then_some(out).flatten()
    }

    /// A page of distinct rows: row `y` has a colour from `y` with a pattern across it, so every row differs.
    fn page(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let v = y.wrapping_mul(2654435761).wrapping_add(x / 7);
            Rgba([(v & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, ((v >> 16) & 0xFF) as u8, 255])
        })
    }

    /// A viewport of `height` rows of `page` from `top`, with a fixed footer of `footer` rows at the bottom.
    fn view(page: &RgbaImage, top: u32, height: u32, footer: u32) -> RgbaImage {
        let mut out = image::imageops::crop_imm(page, 0, top, page.width(), height).to_image();
        for y in height - footer..height {
            for x in 0..page.width() {
                out.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
        out
    }

    #[test]
    fn first_frame_is_the_result() {
        let mut s = Stitcher::new(true);
        let p = page(200, 300);
        assert_eq!(combined(&mut s, None, &p).unwrap(), p);
        assert_eq!(s.status, ScrollingStatus::Successful);
    }

    #[test]
    fn stitches_scrolled_frames_into_the_page() {
        let full = page(300, 1000);
        let mut s = Stitcher::new(false);
        let mut result = combined(&mut s, None, &view(&full, 0, 400, 0)).unwrap();
        result = combined(&mut s, Some(&result), &view(&full, 150, 400, 0)).unwrap();
        result = combined(&mut s, Some(&result), &view(&full, 300, 400, 0)).unwrap();
        assert_eq!(s.status, ScrollingStatus::Successful);
        // The bottom edge (50 rows, a tenth of 400 at least 50) of each frame is cut and filled from the next one.
        let expected = image::imageops::crop_imm(&full, 0, 0, 300, result.height()).to_image();
        assert_eq!(result.height(), 700);
        assert_eq!(result, expected);
    }

    /// The best match of taller frames can lie below a frame that got shorter, as when a display changes size.
    #[test]
    fn a_shorter_frame_without_a_match_ends_the_capture() {
        let full = page(300, 1000);
        let mut s = Stitcher::new(false);
        let result = combined(&mut s, None, &view(&full, 0, 400, 0)).unwrap();
        let result = combined(&mut s, Some(&result), &view(&full, 60, 400, 0)).unwrap();
        let blank = RgbaImage::from_pixel(300, 100, Rgba([1, 2, 3, 255]));
        assert!(combined(&mut s, Some(&result), &blank).is_none());
        assert_eq!(s.status, ScrollingStatus::Failed);
    }

    #[test]
    fn auto_ignore_bottom_edge_drops_a_fixed_footer() {
        let full = page(300, 1000);
        let mut s = Stitcher::new(true);
        let mut result = combined(&mut s, None, &view(&full, 0, 400, 30)).unwrap();
        result = combined(&mut s, Some(&result), &view(&full, 120, 400, 30)).unwrap();
        result = combined(&mut s, Some(&result), &view(&full, 240, 400, 30)).unwrap();
        assert_eq!(s.status, ScrollingStatus::Successful);
        // Every footer but the last is cut away, so the page is continuous above the last frame's footer.
        let body = result.height() - 30;
        let expected = image::imageops::crop_imm(&full, 0, 0, 300, body).to_image();
        assert_eq!(image::imageops::crop_imm(&result, 0, 0, 300, body).to_image(), expected);
        assert_eq!(body, 610);
    }

    #[test]
    fn frame_with_no_match_after_a_match_is_a_best_guess() {
        let full = page(300, 2000);
        let mut s = Stitcher::new(false);
        let mut result = combined(&mut s, None, &view(&full, 0, 400, 0)).unwrap();
        result = combined(&mut s, Some(&result), &view(&full, 100, 400, 0)).unwrap();
        // A frame from far away has no overlap; the last good match is used.
        let far = view(&full, 1500, 400, 0);
        let guess = combined(&mut s, Some(&result), &far).unwrap();
        assert_eq!(s.status, ScrollingStatus::PartiallySuccessful);
        assert!(guess.height() > result.height());
    }

    #[test]
    fn no_match_without_a_previous_match_fails() {
        let full = page(300, 2000);
        let mut s = Stitcher::new(false);
        let result = combined(&mut s, None, &view(&full, 0, 400, 0)).unwrap();
        assert!(combined(&mut s, Some(&result), &view(&full, 1500, 400, 0)).is_none());
        assert_eq!(s.status, ScrollingStatus::Failed);
    }

    #[test]
    fn frame_of_another_width_fails() {
        let mut s = Stitcher::new(true);
        let result = combined(&mut s, None, &page(300, 400)).unwrap();
        assert!(combined(&mut s, Some(&result), &page(301, 400)).is_none());
        assert!(combined(&mut s, Some(&result), &page(300, 401)).is_none());
        assert_eq!(s.status, ScrollingStatus::Failed);
    }

    #[test]
    fn narrow_and_short_frames_do_not_panic() {
        for (w, h) in [(1, 1), (2, 3), (3, 2), (10, 10), (60, 4)] {
            let mut s = Stitcher::new(true);
            let a = page(w, h);
            let r = combined(&mut s, None, &a).unwrap();
            let _ = combined(&mut s, Some(&r), &a);
        }
    }

    struct FakeTarget {
        page: RgbaImage,
        top: u32,
        height: u32,
        step: u32,
        log: Vec<String>,
    }

    impl ScrollTarget for FakeTarget {
        fn activate(&mut self) {
            self.log.push("activate".into());
        }
        fn scroll_to_top(&mut self) {
            self.log.push("top".into());
            self.top = 0;
        }
        fn scroll(&mut self, method: ScrollMethod, amount: u32) {
            self.log.push(format!("{method:?} {amount}"));
            self.top = (self.top + self.step).min(self.page.height() - self.height);
        }
        fn capture(&mut self) -> Option<RgbaImage> {
            Some(image::imageops::crop_imm(&self.page, 0, self.top, self.page.width(), self.height).to_image())
        }
    }

    #[test]
    fn run_scrolls_to_the_end_of_the_page() {
        let full = page(300, 1000);
        let mut target = FakeTarget { page: full.clone(), top: 200, height: 400, step: 170, log: Vec::new() };
        let options = ScrollingOptions {
            start_delay: Duration::ZERO,
            scroll_delay: Duration::ZERO,
            auto_scroll_top: true,
            auto_ignore_bottom_edge: false,
            ..Default::default()
        };
        let stop = AtomicBool::new(false);
        let mut frames = 0;
        let (status, result) = run(&mut target, &options, &stop, |_| frames += 1);
        assert_eq!(status, ScrollingStatus::Successful);
        assert_eq!(result.unwrap(), full);
        assert_eq!(target.log[0], "activate");
        assert_eq!(target.log[1], "top");
        assert_eq!(target.log[2], "MouseWheel 2");
        assert!(frames >= 4);
    }

    /// A view that stays put while a caret (a bar a few rows tall) moves down it, and turns half a view once the caret
    /// leaves it, as TextEdit does with the Down arrow (#1625).
    struct PagingTarget {
        page: RgbaImage,
        top: u32,
        height: u32,
        caret: u32,
    }

    impl ScrollTarget for PagingTarget {
        fn activate(&mut self) {}
        fn scroll_to_top(&mut self) {}
        fn scroll(&mut self, _: ScrollMethod, _: u32) {
            let last_top = self.page.height() - self.height;
            if self.top == last_top && self.caret + 30 >= self.height {
                return;
            }
            self.caret += 30;
            if self.caret + 10 > self.height {
                let turn = (self.height / 2).min(last_top - self.top);
                self.top += turn;
                self.caret -= turn;
            }
        }
        fn capture(&mut self) -> Option<RgbaImage> {
            let mut frame = image::imageops::crop_imm(&self.page, 0, self.top, self.page.width(), self.height).to_image();
            for y in self.caret..(self.caret + 10).min(self.height) {
                for x in 100..104 {
                    frame.put_pixel(x, y, Rgba([0, 0, 255, 255]));
                }
            }
            Some(frame)
        }
    }

    #[test]
    fn run_skips_frames_where_only_the_caret_moved() {
        let full = page(300, 2000);
        let mut target = PagingTarget { page: full.clone(), top: 0, height: 400, caret: 0 };
        let options = ScrollingOptions {
            start_delay: Duration::ZERO,
            scroll_delay: Duration::ZERO,
            auto_ignore_bottom_edge: true,
            scroll_method: ScrollMethod::DownArrow,
            ..Default::default()
        };
        let stop = AtomicBool::new(false);
        let (status, result) = run(&mut target, &options, &stop, |_| {});
        let result = result.unwrap();
        assert_eq!(status, ScrollingStatus::Successful);
        assert_eq!(result.height(), full.height());
        // The page is whole, apart from the caret drawn where each stitched frame had it.
        let caret_free = |img: &RgbaImage| {
            let mut img = img.clone();
            for y in 0..img.height() {
                for x in 100..104 {
                    img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
                }
            }
            img
        };
        assert_eq!(caret_free(&result), caret_free(&full));
    }

    #[test]
    fn only_the_caret_moved_needs_few_changed_rows_and_a_standing_page() {
        let a = page(300, 400);
        let mut b = a.clone();
        for y in 0..50 {
            b.put_pixel(150, y, Rgba([1, 2, 3, 255]));
        }
        assert!(only_the_caret_moved(&a, &b));
        b.put_pixel(150, 50, Rgba([1, 2, 3, 255]));
        assert!(!only_the_caret_moved(&a, &b));
        assert!(!only_the_caret_moved(&a, &page(300, 401)));
        assert!(only_the_caret_moved(&a, &a));
        // A blank page: nothing unchanged holds anything, so it's no evidence the view stood still, nor is a column
        // down the whole view (a scroll bar track) or a grid line in the middle.
        let mut blank = RgbaImage::from_pixel(300, 400, Rgba([255, 255, 255, 255]));
        for y in 0..400 {
            for x in (290..300).chain(150..151) {
                blank.put_pixel(x, y, Rgba([200, 200, 200, 255]));
            }
        }
        let mut moved = blank.clone();
        moved.put_pixel(150, 10, Rgba([0, 0, 0, 255]));
        assert!(!only_the_caret_moved(&blank, &moved));
        // A fixed side pane of text beside a page that scrolled: the pane stands still on every row, but the page's
        // changed rows change more pixels than a caret does.
        let pane = page(300, 400);
        let mut before = RgbaImage::from_pixel(300, 400, Rgba([255, 255, 255, 255]));
        for y in 0..400 {
            for x in 0..120 {
                before.put_pixel(x, y, *pane.get_pixel(x, y));
            }
        }
        let mut after = before.clone();
        for y in (200..220).chain(230..250) {
            for x in 150..250 {
                before.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        for y in (190..210).chain(220..240) {
            for x in 150..250 {
                after.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        assert!(!only_the_caret_moved(&before, &after));
    }

    #[test]
    fn only_the_caret_moved_takes_a_caret_up_to_twelve_pixels_wide_in_the_middle() {
        let a = page(300, 400);
        let caret = |wide: u32| {
            let mut b = a.clone();
            for y in 100..140 {
                for x in 150..150 + wide {
                    b.put_pixel(x, y, Rgba([1, 2, 3, 255]));
                }
            }
            b
        };
        assert!(only_the_caret_moved(&a, &caret(12)));
        assert!(!only_the_caret_moved(&a, &caret(13)));
        // An overlay scroll bar knob 14 pixels wide, still fading at the right edge, beside the caret.
        let mut b = caret(5);
        for y in 0..10 {
            for x in 286..300 {
                b.put_pixel(x, y, Rgba([90, 90, 90, 255]));
            }
        }
        assert!(only_the_caret_moved(&a, &b));
        // Its rows still count towards the eighth: one more is 51 changed rows of 400.
        for x in 286..300 {
            b.put_pixel(x, 10, Rgba([90, 90, 90, 255]));
        }
        assert!(!only_the_caret_moved(&a, &b));
    }

    /// A mostly blank page, a paragraph in its middle and one more line at its end, scrolled by a small last step that
    /// changes fewer than an eighth of the rows. Nothing that stands still holds anything, so with the Down arrow
    /// every frame is still stitched, as with the wheel and in C#: the same frames and the same result. (C#'s matcher
    /// itself misplaces that last step here, as blank rows match at any offset.)
    #[test]
    fn run_stitches_every_frame_of_a_sparse_page() {
        let mut full = RgbaImage::from_pixel(300, 1300, Rgba([255, 255, 255, 255]));
        let text = page(300, 1300);
        for y in (600..640).chain(1260..1280) {
            for x in 20..280 {
                full.put_pixel(x, y, *text.get_pixel(x, y));
            }
        }
        sparse_page_is_stitched_as_with_the_wheel(&full);
        // The same with a scroll bar track down the whole view, which makes every blank row two colours.
        for y in 0..1300 {
            for x in 295..300 {
                full.put_pixel(x, y, Rgba([200, 200, 200, 255]));
            }
        }
        sparse_page_is_stitched_as_with_the_wheel(&full);
    }

    fn sparse_page_is_stitched_as_with_the_wheel(full: &RgbaImage) {
        let frames = |top: u32| image::imageops::crop_imm(full, 0, top, 300, 1000).to_image();
        let changed = frames(270).rows().zip(frames(300).rows()).filter(|(a, b)| !a.clone().eq(b.clone())).count();
        assert!(changed <= 1000 / 8, "{changed} rows changed");
        let outcome = |method| {
            let mut target = FakeTarget { page: full.clone(), top: 0, height: 1000, step: 270, log: Vec::new() };
            let options = ScrollingOptions {
                start_delay: Duration::ZERO,
                scroll_delay: Duration::ZERO,
                auto_ignore_bottom_edge: false,
                scroll_method: method,
                ..Default::default()
            };
            let stop = AtomicBool::new(false);
            let mut heights = Vec::new();
            let (status, result) = run(&mut target, &options, &stop, |r| heights.push(r.height()));
            (status, result, heights)
        };
        let wheel = outcome(ScrollMethod::MouseWheel);
        let down = outcome(ScrollMethod::DownArrow);
        assert_eq!(wheel.2.len(), 3);
        assert_eq!(down.2, wheel.2);
        assert_eq!(down.0, wheel.0);
        assert!(down.1 == wheel.1);
    }

    /// A document of `lines` nearly identical lines of text, 28 rows each (20 of text, 8 blank), that differ only in a
    /// small block holding the line's number, as in the TextEdit and Notepad documents of #1793.
    fn text_document(width: u32, lines: u32) -> RgbaImage {
        RgbaImage::from_fn(width, lines * 28, |x, y| {
            let (line, r) = (y / 28, y % 28);
            let ink = r < 20 && (60..700).contains(&x) && (x / 3 + r) % 5 == 0;
            let number = (4..16).contains(&r) && (52..106).contains(&x) && (line >> ((x - 52) / 6)) & 1 == 1;
            if ink || number { Rgba([0, 0, 0, 255]) } else { Rgba([255, 255, 255, 255]) }
        })
    }

    fn page_down(document: &RgbaImage, height: u32, step: u32) -> (ScrollingStatus, Option<RgbaImage>) {
        let mut target = FakeTarget { page: document.clone(), top: 0, height, step, log: Vec::new() };
        let options = ScrollingOptions {
            start_delay: Duration::ZERO,
            scroll_delay: Duration::ZERO,
            scroll_method: ScrollMethod::PageDown,
            ..Default::default()
        };
        run(&mut target, &options, &AtomicBool::new(false), |_| {})
    }

    #[test]
    fn page_down_stitches_even_one_line_of_overlap() {
        let document = text_document(900, 300);
        for lines in 20..=29 {
            let (status, result) = page_down(&document, 30 * 28 + 2, lines * 28);
            assert_eq!(status, ScrollingStatus::Successful, "{lines} lines");
            assert!(result.unwrap() == document, "{lines} lines");
        }
    }

    #[test]
    fn wheel_waits_for_a_delayed_repaint_without_scrolling_twice() {
        struct Delayed(FakeTarget, bool);
        impl ScrollTarget for Delayed {
            fn activate(&mut self) {}
            fn scroll_to_top(&mut self) {}
            fn scroll(&mut self, _: ScrollMethod, _: u32) {
                assert!(!self.1);
                self.1 = true;
            }
            fn capture(&mut self) -> Option<RgbaImage> {
                let frame = self.0.capture();
                if std::mem::take(&mut self.1) {
                    self.0.scroll(ScrollMethod::MouseWheel, 2);
                }
                frame
            }
        }
        let mut target = Delayed(FakeTarget { page: page(300, 1000), top: 0, height: 400, step: 170, log: vec![] }, false);
        let options = ScrollingOptions { start_delay: Duration::ZERO, scroll_delay: Duration::ZERO, ..Default::default() };
        let (status, result) = run(&mut target, &options, &AtomicBool::new(false), |_| {});
        assert_eq!(status, ScrollingStatus::Successful);
        let image = result.unwrap();
        assert_eq!(image.height(), 1000);
        assert!(image == target.0.page);
    }

    #[test]
    fn run_ends_when_the_screen_can_not_be_read() {
        struct Blind(u32);
        impl ScrollTarget for Blind {
            fn activate(&mut self) {}
            fn scroll_to_top(&mut self) {}
            fn scroll(&mut self, _: ScrollMethod, _: u32) {
                self.0 += 1;
            }
            fn capture(&mut self) -> Option<RgbaImage> {
                None
            }
        }
        let mut target = Blind(0);
        let options = ScrollingOptions { start_delay: Duration::ZERO, scroll_delay: Duration::ZERO, ..Default::default() };
        let (status, result) = run(&mut target, &options, &AtomicBool::new(false), |_| {});
        assert_eq!((status, result, target.0), (ScrollingStatus::Failed, None, MOST_FAILED_CAPTURES - 1));
    }

    #[test]
    fn run_stops_when_asked() {
        let full = page(300, 1000);
        let mut target = FakeTarget { page: full, top: 0, height: 400, step: 100, log: Vec::new() };
        let options = ScrollingOptions { start_delay: Duration::ZERO, scroll_delay: Duration::ZERO, ..Default::default() };
        let stop = AtomicBool::new(false);
        let (_, result) = run(&mut target, &options, &stop, |_| stop.store(true, Ordering::Relaxed));
        assert_eq!(result.unwrap().height(), 400);
    }
}
