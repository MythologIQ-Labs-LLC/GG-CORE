//! Bridge from native blocking threads back into async code (#219 review A3).
//!
//! Native inference runs on `spawn_blocking` threads that outlive the async
//! frame that started them, and can still be running while the Tokio runtime
//! shuts down. `Handle::block_on` panics when a timer future (the bounded
//! stream send) runs on a runtime that has been shut down. Such a panic would
//! unwind through the backend's generation loop and lose the explicit outcome.
//! Every native-thread bridge therefore goes through [`block_on`], which turns
//! that panic into an explicit error. It never blocks indefinitely: a shut-down
//! timer fails immediately instead of waiting to be driven.

use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};

use tokio::runtime::Handle;

/// The runtime this native thread was started from. Errors, instead of
/// panicking, when called outside any Tokio runtime context.
#[cfg_attr(not(feature = "gguf"), allow(dead_code))]
pub(crate) fn current() -> Result<Handle, String> {
    Handle::try_current().map_err(|e| format!("native work has no async runtime: {e}"))
}

/// Drive `future` to completion from a native blocking thread. A panic while
/// driving it (including Tokio's shut-down-runtime timer panic) becomes an
/// explicit error; the future and its borrows are dropped before returning.
pub(crate) fn block_on<F: Future>(rt: &Handle, future: F) -> Result<F::Output, String> {
    catch_unwind(AssertUnwindSafe(|| rt.block_on(future))).map_err(|panic| {
        let reason = panic
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic".into());
        format!("async bridge failed in native work: {reason}")
    })
}

/// A stream frame was delivered. A failed send ends generation. A bridge
/// failure (such as a runtime shut down under the stream) also marks the
/// sender failed, so the truncated stream is never reported as complete.
#[cfg_attr(not(feature = "gguf"), allow(dead_code))]
pub(crate) fn delivered<T, E>(
    rt: &Handle,
    sender: &super::TokenStreamSender,
    send: impl Future<Output = Result<T, E>>,
) -> bool {
    match block_on(rt, send) {
        Ok(sent) => sent.is_ok(),
        Err(_) => {
            sender.record_bridge_failure();
            false
        }
    }
}

#[cfg(test)]
#[path = "native_block_tests.rs"]
mod tests;
