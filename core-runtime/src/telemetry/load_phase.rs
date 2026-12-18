//! Wall-clock timing of model-load phases on the daemon's stderr (#289).
//!
//! A load is rare and can take minutes (custody hashing, page-in, device
//! staging), so each phase prints one `load-phase:` line with its duration.
//! The line names the phase and byte count only, never a path or content.

use std::time::{Duration, Instant};

/// Run `f`, then print how long the phase took.
pub fn timed<T>(phase: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    eprintln!("{}", line(phase, start.elapsed(), None));
    out
}

/// Run `f` over `bytes` of input, then print duration and throughput.
pub fn timed_bytes<T>(phase: &str, bytes: u64, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    eprintln!("{}", line(phase, start.elapsed(), Some(bytes)));
    out
}

fn line(phase: &str, elapsed: Duration, bytes: Option<u64>) -> String {
    let ms = elapsed.as_millis();
    match bytes {
        None => format!("load-phase: {phase} {ms} ms"),
        Some(bytes) => {
            let secs = elapsed.as_secs_f64().max(1e-9);
            let mib_s = bytes as f64 / (1024.0 * 1024.0) / secs;
            format!("load-phase: {phase} {ms} ms {bytes} bytes {mib_s:.0} MiB/s")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{line, timed};
    use std::time::Duration;

    #[test]
    fn lines_carry_phase_duration_and_throughput_only() {
        let plain = line("backend_load", Duration::from_millis(1500), None);
        assert_eq!(plain, "load-phase: backend_load 1500 ms");
        let rate = line("custody_hash", Duration::from_secs(2), Some(4 << 20));
        assert_eq!(
            rate,
            "load-phase: custody_hash 2000 ms 4194304 bytes 2 MiB/s"
        );
    }

    #[test]
    fn timing_returns_the_phase_result_unchanged() {
        assert_eq!(timed("noop", || 7), 7);
    }
}
