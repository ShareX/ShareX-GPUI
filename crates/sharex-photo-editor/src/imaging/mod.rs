//! The Photo editor's pixel maths, ported from `legacy/ShareX.PhotoEditor/Imaging` (PE-03, #123): colour spaces,
//! lookup tables, bitmap and mask operations, the adjustments (with Match Color and HDR Toning) and colour-similarity
//! selection, and the filters, brushes and retouching the tools and the compositor use. Nothing here
//! draws a window.
//!
//! Pixels are premultiplied RGBA `tiny_skia::Pixmap`s, read and written as the C# `0xAARRGGBB` values through
//! [`crate::color::load`] and [`crate::color::store`], so the integer maths is the C# maths. Masks are
//! [`crate::Mask`]s.

pub mod adjustments;
pub mod brush_engine;
pub mod color_lut;
pub mod color_match;
pub mod color_math;
pub mod filter_ops;
pub mod filters;
pub mod flood_fill;
pub mod hdr_toning;
pub mod image_ops;
pub mod inpainting;
pub mod library_effects;
mod library_types;
pub mod mask_ops;
pub mod retouch;
pub mod smart_filters;

pub use color_lut::{LutError, LutSampler};
pub use mask_ops::SelectionMode;

/// Below this much work (in values touched) a job runs on the calling thread: starting threads costs more than it
/// saves on a small image.
const MIN_PARALLEL_WORK: usize = 64 * 1024;

/// Runs `f` on chunks of `items` on several threads (`Parallel.For` over rows or columns). Each chunk is a run of
/// consecutive items with its first index, so the result is the same however the work is split.
pub(crate) fn par_chunks_mut<T: Send>(items: &mut [T], chunk: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    run_chunks(items, chunk, items.len(), f);
}

/// [`par_chunks_mut`] where the work is not the number of items, such as a narrow area of full image rows.
pub(crate) fn par_chunks_mut_with_work<T: Send>(items: &mut [T], chunk: usize, work: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    run_chunks(items, chunk, work, f);
}

/// The CPU's threads, read once (on Linux `available_parallelism` reads the cgroup files on every call).
pub fn cpu_threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

fn run_chunks<T: Send>(items: &mut [T], chunk: usize, work: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let chunk = chunk.max(1);
    let chunks = items.len().div_ceil(chunk);
    let threads = cpu_threads().min(chunks);
    if threads <= 1 || work < MIN_PARALLEL_WORK {
        for (i, c) in items.chunks_mut(chunk).enumerate() {
            f(i * chunk, c);
        }
        return;
    }
    // Hand the chunks out in order to a fixed number of workers.
    let next = std::sync::Mutex::new(items.chunks_mut(chunk).enumerate());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let Some((i, c)) = next.lock().unwrap().next() else { break };
                    f(i * chunk, c);
                }
            });
        }
    });
}

/// Writes an image's columns, as [`par_map`] makes them, into its row-major buffer.
pub(crate) fn store_columns<T>(out: &mut [T], columns: Vec<Vec<T>>) {
    let width = columns.len();
    for (x, column) in columns.into_iter().enumerate() {
        for (y, v) in column.into_iter().enumerate() {
            out[y * width + x] = v;
        }
    }
}

/// Runs `f(i)` for every `i` in `0..count` on several threads and collects the results in order. `cost` is about how
/// many values one item touches (a column's height), which decides whether threads are worth starting.
pub(crate) fn par_map<R: Send>(count: usize, cost: usize, f: impl Fn(usize) -> R + Sync) -> Vec<R> {
    let mut out: Vec<Option<R>> = (0..count).map(|_| None).collect();
    let per_chunk = (count / (4 * cpu_threads())).max(1);
    run_chunks(&mut out, per_chunk, count.saturating_mul(cost), |start, chunk| {
        for (k, slot) in chunk.iter_mut().enumerate() {
            *slot = Some(f(start + k));
        }
    });
    out.into_iter().map(|r| r.expect("every item ran")).collect()
}
