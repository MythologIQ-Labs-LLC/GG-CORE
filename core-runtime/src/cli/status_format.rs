//! Formatting helpers for the status command display.

use super::status::{EventSeverity, GpuStatus, HealthState, SystemStatus};

#[cfg(feature = "advanced")]
use crate::engine::SpeculativeSessionStats;

/// Print status in human-readable format.
pub fn print_status_human(status: &SystemStatus) {
    print_header(status);
    print_models(status);
    print_request_stats(status);
    print_resources(status);
    print_gpus(status);
    print_scheduler(status);
    #[cfg(feature = "advanced")]
    print_speculative(status.speculative_stats.as_ref());
    print_events(status);
}

fn print_header(status: &SystemStatus) {
    let health_icon = match status.health {
        HealthState::Healthy => "V",
        HealthState::Degraded => "!",
        HealthState::Unhealthy => "X",
    };

    println!("====================================================");
    println!(
        "  GG-CORE Status                         v{}",
        status.version.version
    );
    println!("====================================================");
    println!(
        "  Health: {} {:10}  Uptime: {}",
        health_icon,
        status.health,
        format_uptime(status.uptime_secs)
    );
    println!("====================================================");
}

fn print_models(status: &SystemStatus) {
    println!("\nModels ({} loaded)", status.models.len());
    println!("  Name                        | State      | Size     | Req/s");
    println!("  ----------------------------+------------+----------+-------");
    for model in &status.models {
        println!(
            "  {:27} | {:10} | {:>8} | {:>5.1}",
            truncate(&model.name, 27),
            model.state,
            format_bytes(model.size_bytes),
            model.request_count as f64 / status.uptime_secs.max(1) as f64
        );
    }
}

fn print_request_stats(status: &SystemStatus) {
    println!("\nRequest Statistics");
    println!(
        "  Total: {}  Success: {}  Failed: {}",
        status.requests.total_requests,
        status.requests.successful_requests,
        status.requests.failed_requests
    );
    println!(
        "  Throughput: {:.1} req/s    Token Gen: {:.1} tok/s",
        status.requests.requests_per_second, status.requests.tokens_per_second
    );
    println!(
        "  Latency:  Avg {:.1}ms  P50 {}  P95 {}  P99 {}",
        status.requests.avg_latency_ms,
        display_quantile(status.requests.p50_latency_ms),
        display_quantile(status.requests.p95_latency_ms),
        display_quantile(status.requests.p99_latency_ms)
    );
}

/// Only display supported, finite, nonnegative measured percentiles.
pub(super) fn display_quantile(value: Option<f64>) -> String {
    match value {
        Some(ms) if ms.is_finite() && ms >= 0.0 => format!("{ms:.1}ms"),
        _ => "N/A".to_owned(),
    }
}

fn print_resources(status: &SystemStatus) {
    println!("\nResources");
    let resources = &status.resources;
    if resources.memory_limit_bytes == 0 {
        println!("  Admission budget: N/A");
    } else {
        println!(
            "  Admission budget: {:.1}% reserved (limit {})",
            resources.memory_utilization_percent,
            format_bytes(resources.memory_limit_bytes)
        );
    }
    match (
        resources.admission_slots_used,
        resources.admission_slots_limit,
    ) {
        (Some(used), Some(limit)) => println!("  Admission slots: {used}/{limit} occupied"),
        _ => println!("  Admission slots: N/A"),
    }
    if resources.process_rss_available {
        println!("  Daemon RSS: {}", format_bytes(resources.memory_rss_bytes));
    } else {
        println!("  Daemon RSS: N/A");
    }
    if resources.process_cpu_available {
        println!("  Daemon CPU: {:.1}%", resources.cpu_utilization_percent);
    } else {
        println!("  Daemon CPU: N/A");
    }
    println!("  KV cache and thread measurements: N/A");
    println!("  Arena: {}", format_bytes(resources.arena_bytes));
}

fn print_gpus(status: &SystemStatus) {
    if let Some(ref gpus) = status.gpus {
        if !gpus.is_empty() {
            println!("\nGPUs ({} devices)", gpus.len());
            for gpu in gpus {
                print_gpu(gpu);
            }
        }
    }
}

fn print_gpu(gpu: &GpuStatus) {
    println!(
        "  GPU {}: {} | {} | {:.0}% | {:.0}C",
        gpu.gpu_id,
        truncate(&gpu.name, 26),
        format_bytes(gpu.memory_used_bytes),
        gpu.utilization_percent,
        gpu.temperature_celsius
    );
}

fn print_scheduler(status: &SystemStatus) {
    println!("\nScheduler");
    println!("  Queue Depth: {}", status.scheduler.queue_depth);
    println!("  Completed: {}", status.scheduler.completed_requests);
    println!("  Active batches and average batch size: N/A");
}

fn print_events(status: &SystemStatus) {
    if !status.recent_events.is_empty() {
        println!("\nRecent Events (last {})", status.recent_events.len());
        for event in &status.recent_events {
            let icon = match event.severity {
                EventSeverity::Info => "I",
                EventSeverity::Warning => "W",
                EventSeverity::Error => "E",
            };
            println!(
                "  {} {} {}",
                icon,
                truncate(&event.timestamp, 10),
                truncate(&event.message, 54)
            );
        }
    }
}

/// Print only speculative counters that the status IPC actually carries.
/// Missing latency/speedup data is not a measured zero (#222).
#[cfg(feature = "advanced")]
fn print_speculative(stats: Option<&SpeculativeSessionStats>) {
    println!("\nSpeculative Decoding");
    match stats {
        None => println!("  Speculative: disabled"),
        Some(s) => println!("{}", format_speculative_stats(s)),
    }
}

#[cfg(feature = "advanced")]
pub(super) fn format_speculative_stats(s: &SpeculativeSessionStats) -> String {
    let state = if s.auto_disable_count > 0 {
        "auto-disabled"
    } else if s.verification_steps > 0 {
        "enabled"
    } else {
        "disabled"
    };
    let reason_suffix = s
        .auto_disable_reason
        .as_deref()
        .map(|reason| format!(" ({reason})"))
        .unwrap_or_default();
    let header = format!(
        "  Speculative: {state}{reason_suffix} | {:.1}% acceptance | speedup N/A (IPC)",
        s.acceptance_rate * 100.0,
    );
    let counts = format!(
        "  Steps: {}   Draft tokens: {}   Accepted: {}   Rejected: {}",
        s.verification_steps, s.draft_tokens_generated, s.accepted_tokens, s.rejected_tokens,
    );
    let events = if s.auto_disable_count > 0 {
        format!("\n  Auto-disable events: {}", s.auto_disable_count)
    } else {
        String::new()
    };
    format!(
        "{header}\n{counts}\n  Mean draft latency: N/A (IPC)   Mean verify latency: N/A (IPC){events}"
    )
}

/// Format uptime in human-readable form.
pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let minutes = (secs % 3600) / 60;

    if days > 0 {
        format!("{}d {}h {}m", days, hours, minutes)
    } else if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    }
}

/// Format bytes in human-readable form.
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

/// Truncate human-readable status without splitting a UTF-8 codepoint.
/// The byte limit applies only to display; original IPC model IDs are intact.
pub fn truncate(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        return s.to_string();
    }
    if max_len <= 3 {
        return ".".repeat(max_len);
    }
    let mut end = max_len - 3;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}
