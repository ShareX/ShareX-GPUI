//! Work on several frames of an animation at once: the GIF maker and the GIF trimmer give each frame a palette of its
//! own, so the frames can be made in any order.

use std::thread;

/// Most frames worked on at once.
const MAX_AT_ONCE: usize = 8;
/// The memory the pictures of the frames worked on at once may take.
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// As the threads the tools run on have (`sharex_ui::large_stack::STACK_SIZE`): image decoders need it.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// How many frames of `width` x `height` pixels are worked on at once.
pub(crate) fn frames_at_once((width, height): (u32, u32)) -> usize {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    // The picture, and a copy of it at another size.
    let bytes = (width as usize * height as usize).saturating_mul(8).max(1);
    (MAX_BYTES / bytes).clamp(1, MAX_AT_ONCE.min(cores))
}

/// `work` on every frame, each on a thread of its own when there are several. The results are in the frames' order.
pub(crate) fn map_frames<T: Send, R: Send>(frames: Vec<T>, work: impl Fn(T) -> R + Sync) -> Vec<R> {
    if frames.len() <= 1 {
        return frames.into_iter().map(work).collect();
    }
    let work = &work;
    thread::scope(|scope| {
        let started: Vec<_> = frames
            .into_iter()
            .map(|frame| thread::Builder::new().name("gif-frame".into()).stack_size(STACK_SIZE).spawn_scoped(scope, move || work(frame)).expect("a thread for a frame"))
            .collect();
        started.into_iter().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_frames_are_worked_on_a_few_at_once() {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(frames_at_once((1, 1)), MAX_AT_ONCE.min(cores));
        assert_eq!(frames_at_once((7680, 4320)), 1);
        assert_eq!(frames_at_once((u32::MAX, u32::MAX)), 1);
        assert_eq!(frames_at_once((0, 0)), MAX_AT_ONCE.min(cores));
    }

    #[test]
    fn results_keep_the_order_of_the_frames() {
        let slow_first = |i: u64| {
            thread::sleep(std::time::Duration::from_millis(20 - i * 4));
            i * 10
        };
        assert_eq!(map_frames(vec![0, 1, 2, 3, 4], slow_first), [0, 10, 20, 30, 40]);
        assert_eq!(map_frames(vec![5], |i: u64| i), [5]);
        assert!(map_frames(Vec::<u64>::new(), |i| i).is_empty());
    }
}
