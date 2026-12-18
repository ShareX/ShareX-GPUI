//! Dedicated 8 MiB stack worker threads for heavy background tasks (#1533).
//!
//! GPUI's [`BackgroundExecutor`](gpui::BackgroundExecutor) runs tasks on Grand Central Dispatch worker threads on
//! macOS (512 KiB stack), the Win32 thread pool on Windows (1 MiB default image reserve), and `std::thread` workers on
//! Linux (2 MiB minimum, typically 8 MiB under glibc's default `RLIMIT_STACK`). Deep `serde` serialization, archive
//! readers, image decoders and effects, font/SVG parsers, and ONNX inference can outgrow 512 KiB–1 MiB stacks,
//! especially in debug builds.
//!
//! [`spawn`], [`spawn_fallible`], and [`spawn_opt`] run blocking closures on a dedicated OS thread with an explicit
//! [`STACK_SIZE`] (8 MiB) stack and deliver the outcome over a oneshot channel without occupying a background-executor
//! worker thread. Both thread-creation failures and panics inside `work` resolve the returned future cleanly so
//! awaiting UI tasks never hang.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// Stack size of heavy background worker threads on macOS, Windows, and Linux: 8 MiB.
pub const STACK_SIZE: usize = 8 * 1024 * 1024;

/// Failure to start or finish work on a large-stack worker thread.
#[derive(Debug)]
pub enum LargeStackError {
    /// The operating system could not create the worker thread.
    Spawn(std::io::Error),
    /// The closure panicked on the worker thread, or its channel closed before sending a result.
    Panicked(String),
}

impl fmt::Display for LargeStackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(err) => write!(f, "cannot start background worker thread: {err}"),
            Self::Panicked(msg) if msg.is_empty() => f.write_str("background worker thread panicked"),
            Self::Panicked(msg) => write!(f, "background worker thread panicked: {msg}"),
        }
    }
}

impl std::error::Error for LargeStackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(err) => Some(err),
            Self::Panicked(_) => None,
        }
    }
}

impl From<LargeStackError> for std::io::Error {
    fn from(err: LargeStackError) -> Self {
        match err {
            LargeStackError::Spawn(io) => io,
            other => std::io::Error::other(other.to_string()),
        }
    }
}

impl From<LargeStackError> for String {
    fn from(err: LargeStackError) -> Self {
        err.to_string()
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        String::new()
    }
}

enum TaskState<T> {
    Running(futures_channel::oneshot::Receiver<Result<T, LargeStackError>>),
    SpawnFailed(Option<LargeStackError>),
}

/// Future resolving to the outcome of a closure running on an 8 MiB stack worker thread.
#[must_use = "futures do nothing unless you `.await` or poll them, or call `.detach()`"]
pub struct LargeStackTask<T> {
    state: TaskState<T>,
}

impl<T> LargeStackTask<T> {
    fn from_spawn(
        rx: futures_channel::oneshot::Receiver<Result<T, LargeStackError>>,
        spawned: std::io::Result<std::thread::JoinHandle<()>>,
    ) -> Self {
        match spawned {
            Ok(_handle) => Self { state: TaskState::Running(rx) },
            Err(err) => Self { state: TaskState::SpawnFailed(Some(LargeStackError::Spawn(err))) },
        }
    }

    /// Detaches the future so the worker thread finishes in the background; logs any thread-creation failure.
    pub fn detach(self) {
        if let TaskState::SpawnFailed(Some(err)) = self.state {
            log::error!("{err}");
        }
    }
}

impl<T> Future for LargeStackTask<T> {
    type Output = Result<T, LargeStackError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut self.state {
            TaskState::Running(rx) => match Pin::new(rx).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(result)) => Poll::Ready(result),
                Poll::Ready(Err(_canceled)) => Poll::Ready(Err(LargeStackError::Panicked(
                    "worker channel closed before sending a result".into(),
                ))),
            },
            TaskState::SpawnFailed(err) => Poll::Ready(Err(
                err.take().unwrap_or_else(|| LargeStackError::Panicked("polled after completion".into())),
            )),
        }
    }
}

/// Future resolving to `Result<T, E>` from a fallible closure running on an 8 MiB stack worker thread.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct LargeStackFallibleTask<T, E> {
    inner: LargeStackTask<Result<T, E>>,
}

impl<T, E: From<LargeStackError>> Future for LargeStackFallibleTask<T, E> {
    type Output = Result<T, E>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.inner).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(result)) => Poll::Ready(result),
            Poll::Ready(Err(err)) => Poll::Ready(Err(E::from(err))),
        }
    }
}

/// Future resolving to `Option<T>` from a closure running on an 8 MiB stack worker thread.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct LargeStackOptionTask<T> {
    inner: LargeStackTask<Option<T>>,
}

impl<T> Future for LargeStackOptionTask<T> {
    type Output = Option<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.inner).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(value)) => Poll::Ready(value),
            Poll::Ready(Err(err)) => {
                log::error!("{err}");
                Poll::Ready(None)
            }
        }
    }
}

/// Spawns `work` immediately on a dedicated OS thread named `name` with an 8 MiB stack ([`STACK_SIZE`]).
pub fn spawn<T, F>(name: impl Into<String>, work: F) -> LargeStackTask<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let name = name.into().replace('\0', "");
    let (tx, rx) = futures_channel::oneshot::channel();
    let spawned = std::thread::Builder::new().name(name).stack_size(STACK_SIZE).spawn(move || {
        let outcome = match sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
            Ok(value) => Ok(value),
            Err(payload) => {
                let msg = panic_message(payload.as_ref());
                log::error!("large-stack worker panicked: {msg}");
                Err(LargeStackError::Panicked(msg))
            }
        };
        let _ = tx.send(outcome);
    });
    LargeStackTask::from_spawn(rx, spawned)
}

/// Spawns a `Result`-returning closure on an 8 MiB stack worker thread and folds thread-creation or panic errors into
/// `E` (`anyhow::Error`, `std::io::Error`, `String`, or any error implementing `From<LargeStackError>`).
pub fn spawn_fallible<T, E, F>(name: impl Into<String>, work: F) -> LargeStackFallibleTask<T, E>
where
    T: Send + 'static,
    E: From<LargeStackError> + Send + 'static,
    F: FnOnce() -> Result<T, E> + Send + 'static,
{
    LargeStackFallibleTask { inner: spawn(name, work) }
}

/// Spawns an `Option`-returning closure on an 8 MiB stack worker thread, logging any thread-creation or panic error
/// and resolving to `None`.
pub fn spawn_opt<T, F>(name: impl Into<String>, work: F) -> LargeStackOptionTask<T>
where
    T: Send + 'static,
    F: FnOnce() -> Option<T> + Send + 'static,
{
    LargeStackOptionTask { inner: spawn(name, work) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;
    use std::sync::mpsc;
    use std::time::Duration;

    fn block_on<F: Future>(fut: F) -> F::Output {
        let (notify_tx, notify_rx) = mpsc::channel();
        struct SignalWaker(mpsc::Sender<()>);
        impl std::task::Wake for SignalWaker {
            fn wake(self: std::sync::Arc<Self>) {
                let _ = self.0.send(());
            }
        }
        let waker = std::task::Waker::from(std::sync::Arc::new(SignalWaker(notify_tx)));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            if let Poll::Ready(output) = fut.as_mut().poll(&mut cx) {
                return output;
            }
            notify_rx.recv_timeout(Duration::from_secs(10)).expect("large-stack task timed out");
        }
    }

    #[inline(never)]
    fn deep_recursion(depth: usize, seed: u8) -> u64 {
        let mut frame = [seed; 4096];
        frame[depth % frame.len()] = frame[depth % frame.len()].wrapping_add(1);
        let probe = std::hint::black_box(&frame)[depth % frame.len()] as u64;
        if depth == 0 {
            probe
        } else {
            let child = deep_recursion(depth - 1, seed.wrapping_add(1));
            // Touch `frame` after the recursive call so the compiler cannot tail-call eliminate it.
            std::hint::black_box(frame[0] as u64).wrapping_add(child).wrapping_add(probe)
        }
    }

    #[test]
    fn executes_deep_recursion_and_large_locals_beyond_512_kib_and_1_mib_stacks() {
        // 1,024 active 4 KiB frames (> 4 MiB of live stack, > 8x macOS GCD's 512 KiB and > 4x Windows's 1 MiB default).
        let total = block_on(spawn("deep-recursion-test", || deep_recursion(1024, 3))).expect("worker should succeed");
        assert!(total > 1024);

        // Also check a single multi-MiB stack local, matching `backup.rs`'s regression check.
        let byte = block_on(spawn("large-local-test", || {
            let locals = [7u8; 2 * 1024 * 1024];
            std::hint::black_box(&locals)[12_345]
        }))
        .expect("worker should succeed");
        assert_eq!(byte, 7);
    }

    #[test]
    fn worker_panic_returns_clean_error_without_hanging() {
        let err = block_on(spawn("panic-str-test", || -> i32 {
            panic!("synthetic stack worker failure");
        }))
        .expect_err("panic should resolve as Err");
        assert!(matches!(&err, LargeStackError::Panicked(msg) if msg == "synthetic stack worker failure"));
        assert!(err.to_string().contains("synthetic stack worker failure"));

        let anyhow_res: anyhow::Result<i32> = block_on(spawn_fallible("panic-fallible-test", || -> anyhow::Result<i32> {
            panic!("{}", String::from("owned panic payload"));
        }));
        let msg = anyhow_res.expect_err("panic should convert into anyhow::Error").to_string();
        assert!(msg.contains("owned panic payload"), "got: {msg}");

        let opt_res = block_on(spawn_opt("panic-opt-test", || -> Option<i32> {
            panic!("opt panic");
        }));
        assert_eq!(opt_res, None);
    }

    #[test]
    fn spawn_failure_propagates_io_error_cleanly() {
        let (_tx, rx) = futures_channel::oneshot::channel::<Result<u32, LargeStackError>>();
        let io_err = std::io::Error::new(std::io::ErrorKind::WouldBlock, "resource temporarily unavailable");
        let task = LargeStackTask::from_spawn(rx, Err(io_err));

        let err = block_on(task).expect_err("spawn failure must return Err");
        assert!(err.source().is_some());
        let converted = std::io::Error::from(err);
        assert_eq!(converted.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn dropped_sender_and_interior_nul_thread_name_are_handled_safely() {
        let (tx, rx) = futures_channel::oneshot::channel::<Result<u32, LargeStackError>>();
        drop(tx);
        let handle = std::thread::spawn(|| {});
        let err = block_on(LargeStackTask::from_spawn(rx, Ok(handle))).expect_err("closed channel must error");
        assert!(matches!(err, LargeStackError::Panicked(_)));

        let ok = block_on(spawn("worker\0with\0nul", || 42usize)).expect("sanitized name must spawn");
        assert_eq!(ok, 42);
    }
}
