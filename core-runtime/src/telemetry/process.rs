//! Process-local measurements taken in the daemon at IPC snapshot time.
//! No polling thread, subprocess, PID lookup or per-token work.

use super::MetricsSnapshot;

impl MetricsSnapshot {
    pub(crate) fn record_process(&mut self) {
        #[cfg(windows)]
        windows::sample(self);
    }
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct CpuWindow {
    previous: Option<(std::time::Instant, u64, u32)>,
    percent: Option<f64>,
}

#[cfg(any(windows, test))]
impl CpuWindow {
    // GetProcessTimes counts 100 ns ticks across all threads.
    fn update(&mut self, now: std::time::Instant, ticks: u64, processors: u32) -> Option<f64> {
        let current = (now, ticks, processors);
        let Some((start, before, count)) = self.previous else {
            self.previous = Some(current);
            return None;
        };
        let elapsed = now.saturating_duration_since(start);
        if count != processors || processors == 0 || ticks < before || now < start {
            self.previous = Some(current);
            self.percent = None;
        } else if elapsed >= std::time::Duration::from_millis(250) {
            let pct = (ticks - before) as f64 / (100_000.0 * elapsed.as_secs_f64() * count as f64);
            self.percent = (pct <= 100.0).then_some(pct);
            self.previous = Some(current);
        }
        self.percent
    }
}

#[cfg(windows)]
mod windows {
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{
        GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes,
    };

    use super::{CpuWindow, MetricsSnapshot};

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub(super) fn sample(snapshot: &mut MetricsSnapshot) {
        static CPU: OnceLock<Mutex<CpuWindow>> = OnceLock::new();
        // SAFETY: the pseudo-handle belongs to this process and requires no close.
        // All output buffers live through the calls and are read only on success.
        unsafe {
            let process = GetCurrentProcess();
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let mut memory = PROCESS_MEMORY_COUNTERS {
                cb: size,
                ..Default::default()
            };
            if GetProcessMemoryInfo(process, &mut memory, size) != 0 {
                snapshot.gauges.insert(
                    "core_process_rss_bytes".into(),
                    memory.WorkingSetSize as f64,
                );
            }

            let Ok(mut cpu) = CPU.get_or_init(Mutex::default).lock() else {
                return;
            };
            let mut created = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            if GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) == 0 {
                *cpu = CpuWindow::default();
                return;
            }
            // ALL_PROCESSOR_GROUPS includes every active logical processor.
            let count = GetActiveProcessorCount(u16::MAX);
            let total = ticks(kernel).saturating_add(ticks(user));
            snapshot
                .gauges
                .insert("core_process_cpu_seconds".into(), total as f64 / 1e7);
            if let Some(percent) = cpu.update(Instant::now(), total, count) {
                snapshot
                    .gauges
                    .insert("core_process_cpu_percent".into(), percent);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn cpu_window_preserves_idle_and_rejects_bad_intervals() {
        let mut cpu = CpuWindow::default();
        let t = Instant::now();
        let second = Duration::from_secs(1);
        assert_eq!(cpu.update(t, 0, 4), None);
        assert_eq!(cpu.update(t + Duration::from_millis(10), 0, 4), None);
        assert_eq!(cpu.update(t + second, 10_000_000, 4), Some(25.0));
        assert_eq!(cpu.update(t + second * 2, 10_000_000, 4), Some(0.0));
        assert_eq!(cpu.update(t + second * 3, 0, 4), None);
        assert_eq!(cpu.update(t + second * 4, 90_000_000, 4), None);
        assert_eq!(cpu.update(t + second * 5, 90_000_000, 2), None);
        assert_eq!(cpu.update(t + second * 6, 90_000_000, 0), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_process_gauges_are_populated() {
        let mut snapshot = crate::telemetry::MetricsStore::new().snapshot();
        snapshot.record_process();
        assert!(snapshot.gauges["core_process_rss_bytes"] > 0.0);
        assert!(snapshot.gauges["core_process_cpu_seconds"] >= 0.0);
    }
}
