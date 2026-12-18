//! Panics that ShareX expects and catches. The panic hook runs before the stack unwinds, so it cannot see whether a
//! `catch_unwind` further up will stop the panic. Code that catches one goes through [`catch_unwind`] instead, which
//! marks the thread while it runs: the hook then knows the panic is caught and the app goes on, and shows no crash
//! report for it ([`is_catching`]).

use std::cell::Cell;
use std::panic::UnwindSafe;

thread_local! {
    /// How many [`catch_unwind`] calls are running on this thread.
    static CATCHING: Cell<u32> = const { Cell::new(0) };
}

/// `std::panic::catch_unwind`, with [`is_catching`] true on this thread while `f` runs.
pub fn catch_unwind<R>(f: impl FnOnce() -> R + UnwindSafe) -> std::thread::Result<R> {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            let _ = CATCHING.try_with(|c| c.set(c.get().saturating_sub(1)));
        }
    }
    let _ = CATCHING.try_with(|c| c.set(c.get() + 1));
    let _leave = Leave;
    std::panic::catch_unwind(f)
}

/// Whether a panic on this thread now is caught by a [`catch_unwind`] around it.
pub fn is_catching() -> bool {
    CATCHING.try_with(|c| c.get() > 0).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_is_marked_only_while_the_closure_runs() {
        assert!(!is_catching());
        let seen = catch_unwind(is_catching);
        assert_eq!(seen.ok(), Some(true));
        assert!(!is_catching());
        // A panic leaves the mark too, and nested calls keep it until the outer one is done.
        let outer = catch_unwind(|| {
            let inner = catch_unwind(|| -> () { panic!("caught") });
            assert!(inner.is_err());
            is_catching()
        });
        assert_eq!(outer.ok(), Some(true));
        assert!(!is_catching());
    }
}
