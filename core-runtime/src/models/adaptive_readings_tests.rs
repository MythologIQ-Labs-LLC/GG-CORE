//! The production readings source (model-free): the host reading follows
//! the platform, and the device reading never waits for the allocation gate.

use std::sync::mpsc;

use super::*;
use crate::engine::gpu_admission::lock_gpu_allocation;

#[test]
fn host_reading_is_known_only_where_it_is_read() {
    let reading = HostReadings.host_available();
    assert_eq!(reading.is_some(), cfg!(windows), "{reading:?}");
    if let Some(available) = reading {
        assert!(available > 0);
    }
}

/// With the gate held elsewhere the reading is unknown at once and no
/// native device call is made; a blocking lock would hang this test.
#[test]
fn device_reading_is_unknown_while_the_allocation_gate_is_held() {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _gate = lock_gpu_allocation().expect("gate");
        ready_tx.send(()).expect("ready");
        let _ = release_rx.recv();
    });
    ready_rx.recv().expect("gate held");
    assert_eq!(host_readings().device_free(), None);
    release_tx.send(()).expect("release");
    holder.join().expect("holder");
}
