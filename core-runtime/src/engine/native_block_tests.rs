//! Native-thread async bridge under runtime shutdown (#219 review A3).

use std::time::Duration;

use super::{block_on, current};
use crate::engine::{StreamBound, StreamTerminal, TokenStream};

fn shut_down_runtime() -> tokio::runtime::Handle {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = rt.handle().clone();
    drop(rt); // drivers, including the timer, are shut down here
    handle
}

/// A timer future on a shut-down runtime is an explicit error, not a panic
/// that unwinds through native generation.
#[test]
fn timer_after_runtime_shutdown_is_an_error_not_a_panic() {
    let handle = shut_down_runtime();
    let outcome = std::panic::catch_unwind(|| {
        block_on(&handle, async {
            tokio::time::sleep(Duration::from_millis(5)).await
        })
    });
    let result = outcome.expect("bridge must not propagate the shutdown panic");
    assert!(result.is_err(), "a shut-down timer cannot report success");
}

/// The bounded stream send a native stream uses for tokens and its terminal
/// frame fails explicitly once the runtime is gone, while a consumer that is
/// still attached but not reading leaves the channel full.
#[test]
fn stream_send_after_runtime_shutdown_fails_without_panicking() {
    let handle = shut_down_runtime();
    let bound = StreamBound::for_request(Duration::from_secs(30), Duration::from_secs(60));
    let (sender, _receiver) = TokenStream::new(1, bound);
    let first = block_on(&handle, sender.token(1)).expect("free capacity needs no timer");
    assert!(first.is_ok());
    let blocked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        block_on(&handle, sender.end(StreamTerminal::Complete))
    }));
    let blocked = blocked.expect("bridge must not propagate the shutdown panic");
    assert!(
        blocked.is_err(),
        "a full stream after shutdown cannot succeed"
    );
}

#[test]
fn outside_a_runtime_current_is_an_error() {
    let result = std::thread::spawn(current).join().unwrap();
    assert!(result.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn on_a_live_runtime_the_bridge_completes_normally() {
    let handle = tokio::runtime::Handle::current();
    let value = tokio::task::spawn_blocking(move || {
        block_on(&handle, async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            7
        })
    })
    .await
    .unwrap();
    assert_eq!(value.unwrap(), 7);
}

/// A bridge failure while sending marks the stream failed, so a stream cut
/// short by runtime shutdown can never be reported as complete (review F1).
#[test]
fn bridge_failure_marks_the_stream_failed() {
    let handle = shut_down_runtime();
    let bound = StreamBound::for_request(Duration::from_secs(30), Duration::from_secs(60));
    let (sender, mut receiver) = TokenStream::new(1, bound);
    assert!(super::delivered(&handle, &sender, sender.token(1)));
    assert!(sender.failure().is_none());
    assert!(!super::delivered(&handle, &sender, sender.token(2)));
    assert!(sender.failure().is_some(), "truncation not recorded");
    let first = futures::executor::block_on(receiver.next());
    assert!(matches!(first, Some(crate::engine::StreamItem::Token(1))));
    assert!(sender.try_end(StreamTerminal::Error("cut".into())));
}
