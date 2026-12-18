//! Status command implementation for GG-CORE.

use serde::{Deserialize, Serialize};

#[cfg(feature = "advanced")]
use crate::engine::SpeculativeSessionStats;

use super::ipc_client::{CliError, CliIpcClient};
use super::status_format::print_status_human;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStatus {
    pub health: HealthState,
    pub uptime_secs: u64,
    pub version: VersionInfo,
    pub models: Vec<ModelStatus>,
    pub requests: RequestStats,
    pub resources: ResourceUtilization,
    pub scheduler: SchedulerStatus,
    pub gpus: Option<Vec<GpuStatus>>,
    pub recent_events: Vec<Event>,
    /// Aggregate speculative decoding statistics, when the `advanced` feature
    /// is enabled and speculative decoding has been active this session.
    /// No prompt or output text is stored here — see T3 threat model.
    #[cfg(feature = "advanced")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speculative_stats: Option<SpeculativeSessionStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Healthy,
    Degraded,
    Unhealthy,
}

impl std::fmt::Display for HealthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HealthState::Healthy => write!(f, "healthy"),
            HealthState::Degraded => write!(f, "degraded"),
            HealthState::Unhealthy => write!(f, "unhealthy"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInfo {
    pub version: String,
    pub commit: String,
    pub build_date: String,
    pub rust_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStatus {
    pub name: String,
    pub format: String,
    pub size_bytes: u64,
    pub loaded_at: String,
    pub request_count: u64,
    pub avg_latency_ms: f64,
    pub state: ModelState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    Loading,
    Ready,
    Unloading,
    Error,
}

impl std::fmt::Display for ModelState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelState::Loading => write!(f, "loading"),
            ModelState::Ready => write!(f, "ready"),
            ModelState::Unloading => write!(f, "unloading"),
            ModelState::Error => write!(f, "error"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestStats {
    pub total_requests: u64,
    pub successful_requests: u64,
    pub failed_requests: u64,
    pub requests_per_second: f64,
    pub avg_latency_ms: f64,
    /// Observed latency quantiles, if a genuine distribution is available.
    /// The current IPC histogram exposes count/sum/min/max only.
    pub p50_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
    pub p99_latency_ms: Option<f64>,
    pub tokens_generated: u64,
    pub tokens_per_second: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceUtilization {
    #[serde(default)]
    pub process_rss_available: bool,
    #[serde(default)]
    pub process_cpu_available: bool,
    #[serde(default)]
    pub admission_slots_used: Option<u64>,
    #[serde(default)]
    pub admission_slots_limit: Option<u64>,
    pub memory_rss_bytes: u64,
    pub kv_cache_bytes: u64,
    pub arena_bytes: u64,
    pub memory_limit_bytes: u64,
    pub memory_utilization_percent: f64,
    pub cpu_utilization_percent: f64,
    pub active_threads: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerStatus {
    pub queue_depth: u64,
    pub active_batches: u64,
    pub pending_requests: u64,
    pub completed_requests: u64,
    pub avg_batch_size: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuStatus {
    pub gpu_id: u32,
    pub name: String,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub utilization_percent: f64,
    pub temperature_celsius: f64,
    pub power_draw_watts: f64,
    pub power_limit_watts: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub timestamp: String,
    pub event_type: String,
    pub message: String,
    pub severity: EventSeverity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSeverity {
    Info,
    Warning,
    Error,
}

/// Run the status command and display results.
pub async fn run_status(socket_path: &str, json_output: bool) -> i32 {
    match fetch_status(socket_path).await {
        Ok(status) => {
            if json_output {
                println!("{}", serde_json::to_string_pretty(&status).unwrap());
            } else {
                print_status_human(&status);
            }
            0
        }
        Err(e) => {
            eprintln!("Error fetching status: {}", e);
            match e {
                CliError::ConnectionFailed(_) | CliError::Timeout => 3,
                _ => 1,
            }
        }
    }
}

/// Fetch status from the IPC server.
async fn fetch_status(socket_path: &str) -> Result<SystemStatus, CliError> {
    let client = CliIpcClient::new(socket_path.to_string());
    let health_response = client.get_health_report().await?;
    let report = health_response.report;
    let metrics = client.get_metrics().await.ok();
    let models_response = client.get_models().await.ok();

    let status = build_status(health_response.ok, report, metrics, models_response);
    Ok(status)
}

fn build_status(
    health_ok: bool,
    report: Option<crate::health::HealthReport>,
    metrics: Option<crate::telemetry::MetricsSnapshot>,
    models_response: Option<crate::ipc::ModelsListResponse>,
) -> SystemStatus {
    let total_requests = get_counter(&metrics, "core_requests_total");
    let successful_requests = get_counter(&metrics, "core_requests_success");
    let failed_requests = get_counter(&metrics, "core_requests_failed");
    let tokens_generated = get_counter(&metrics, "core_tokens_output_total");
    let arena_bytes = get_gauge(&metrics, "core_arena_used_bytes") as u64;
    let queue_depth = report
        .as_ref()
        .map(|r| r.queue_depth as u64)
        .unwrap_or_else(|| get_gauge(&metrics, "core_queue_depth") as u64);
    let (memory_limit_bytes, memory_utilization_percent) = memory_budget(metrics.as_ref());
    let process_gauge = |key: &str| metrics.as_ref()?.gauges.get(key).copied();
    let slot_count = |key: &str| {
        process_gauge(key)
            .filter(|v| *v >= 0.0 && *v < u64::MAX as f64 && v.fract() == 0.0)
            .map(|v| v as u64)
    };
    let slots = slot_count("core_admission_slots_used")
        .zip(slot_count("core_admission_slots_limit"))
        .filter(|(used, limit)| *limit > 0 && used <= limit);
    let rss = process_gauge("core_process_rss_bytes")
        .filter(|v| *v > 0.0 && *v < u64::MAX as f64 && v.fract() == 0.0);
    let cpu = process_gauge("core_process_cpu_percent").filter(|v| (0.0..=100.0).contains(v));

    let latency_hist = metrics
        .as_ref()
        .and_then(|m| m.histograms.get("core_inference_latency_ms"));
    let avg_latency_ms = latency_hist
        .map(|h| {
            if h.count > 0 {
                h.sum / h.count as f64
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);

    let uptime_secs = report.as_ref().map(|r| r.uptime_secs).unwrap_or(1).max(1);
    let rps = total_requests as f64 / uptime_secs as f64;
    let tps = tokens_generated as f64 / uptime_secs as f64;

    let models = build_models_list(&models_response);

    // Readiness is not the full health state. A partial IPC response cannot
    // certify healthy status, and a busy/degraded daemon is not necessarily dead.
    let health = match report.as_ref() {
        Some(r)
            if matches!(r.state, crate::health::HealthState::Unhealthy)
                || !r.accepting_requests =>
        {
            HealthState::Unhealthy
        }
        Some(r)
            if !health_ok
                || !r.ready
                || matches!(r.state, crate::health::HealthState::Degraded)
                || metrics.is_none()
                || models_response.is_none() =>
        {
            HealthState::Degraded
        }
        Some(_) => HealthState::Healthy,
        None if health_ok => HealthState::Degraded,
        None => HealthState::Unhealthy,
    };

    SystemStatus {
        health,
        uptime_secs,
        version: VersionInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: option_env!("VERGEN_GIT_SHA")
                .unwrap_or("unknown")
                .to_string(),
            build_date: option_env!("VERGEN_BUILD_DATE")
                .unwrap_or("unknown")
                .to_string(),
            rust_version: option_env!("VERGEN_RUSTC_SEMVER")
                .unwrap_or("unknown")
                .to_string(),
        },
        models,
        requests: RequestStats {
            total_requests,
            successful_requests,
            failed_requests,
            requests_per_second: rps,
            avg_latency_ms,
            // A min/max/sum/count summary cannot determine percentiles:
            // report unknown, never invented numbers (or a fabricated zero).
            p50_latency_ms: None,
            p95_latency_ms: None,
            p99_latency_ms: None,
            tokens_generated,
            tokens_per_second: tps,
        },
        resources: ResourceUtilization {
            admission_slots_used: slots.map(|s| s.0),
            admission_slots_limit: slots.map(|s| s.1),
            process_rss_available: rss.is_some(),
            process_cpu_available: cpu.is_some(),
            memory_rss_bytes: rss.unwrap_or_default() as u64,
            kv_cache_bytes: 0,
            arena_bytes,
            memory_limit_bytes,
            memory_utilization_percent,
            cpu_utilization_percent: cpu.unwrap_or_default(),
            active_threads: 0,
        },
        scheduler: SchedulerStatus {
            queue_depth,
            active_batches: 0,
            pending_requests: queue_depth,
            completed_requests: total_requests,
            avg_batch_size: 0.0,
        },
        gpus: None,
        recent_events: [
            report.is_none().then(|| Event {
                timestamp: "N/A".into(),
                event_type: "status_ipc".into(),
                message: "Full health IPC report unavailable; status is incomplete".into(),
                severity: EventSeverity::Warning,
            }),
            metrics.is_none().then(|| Event {
                timestamp: "N/A".into(),
                event_type: "status_ipc".into(),
                message: "Metrics IPC response unavailable; statistics are incomplete".into(),
                severity: EventSeverity::Warning,
            }),
            models_response.is_none().then(|| Event {
                timestamp: String::new(),
                event_type: "status_ipc".into(),
                message: "Models IPC response unavailable; model list is incomplete".into(),
                severity: EventSeverity::Warning,
            }),
        ]
        .into_iter()
        .flatten()
        .collect(),
        #[cfg(feature = "advanced")]
        speculative_stats: build_speculative_stats(&metrics),
    }
}

/// Derive `SpeculativeSessionStats` from the Prometheus speculative counters that
/// flow over the metrics channel (B-21h). Returns `None` when no speculation has
/// run. Latency / net-speedup / auto-disable are not carried on the metrics channel
/// (they live in the in-process telemetry) and are left at defaults until a
/// dedicated IPC status field surfaces them.
#[cfg(feature = "advanced")]
fn build_speculative_stats(
    metrics: &Option<crate::telemetry::MetricsSnapshot>,
) -> Option<SpeculativeSessionStats> {
    let verification_steps = get_counter(metrics, "core_speculative_drafts_total");
    if verification_steps == 0 {
        return None;
    }
    let accepted_tokens = get_counter(metrics, "core_speculative_accepted_tokens");
    let rejected_tokens = get_counter(metrics, "core_speculative_rejected_tokens");
    let draft_tokens_generated = accepted_tokens + rejected_tokens;
    let acceptance_rate = if draft_tokens_generated > 0 {
        accepted_tokens as f32 / draft_tokens_generated as f32
    } else {
        0.0
    };
    Some(SpeculativeSessionStats {
        draft_tokens_generated,
        verification_steps,
        accepted_tokens,
        rejected_tokens,
        mean_accepted_length: accepted_tokens as f32 / verification_steps as f32,
        acceptance_rate,
        mean_draft_latency_us: 0.0,
        mean_verify_latency_us: 0.0,
        net_speedup: 0.0,
        auto_disable_count: 0,
        auto_disable_reason: None,
    })
}

fn get_counter(m: &Option<crate::telemetry::MetricsSnapshot>, key: &str) -> u64 {
    m.as_ref()
        .and_then(|m| m.counters.get(key).copied())
        .unwrap_or(0)
}

// Preserve the legacy numeric schema. A zero limit means no complete budget
// sample. Never divide registry bytes (historically called RSS) by this limit.
fn memory_budget(metrics: Option<&crate::telemetry::MetricsSnapshot>) -> (u64, f64) {
    let Some(gauges) = metrics.map(|m| &m.gauges) else {
        return (0, 0.0);
    };
    let (Some(&limit), Some(&used)) = (
        gauges.get("core_memory_limit_bytes"),
        gauges.get("core_memory_reserved_bytes"),
    ) else {
        return (0, 0.0);
    };
    if !(1.0..=9_007_199_254_740_991.0).contains(&limit)
        || !(0.0..=limit).contains(&used)
        || limit.fract() != 0.0
        || used.fract() != 0.0
    {
        return (0, 0.0);
    }
    (limit as u64, used / limit * 100.0)
}

fn get_gauge(m: &Option<crate::telemetry::MetricsSnapshot>, key: &str) -> f64 {
    m.as_ref()
        .and_then(|m| m.gauges.get(key).copied())
        .unwrap_or(0.0)
}

fn build_models_list(resp: &Option<crate::ipc::ModelsListResponse>) -> Vec<ModelStatus> {
    resp.as_ref()
        .map(|r| {
            r.models
                .iter()
                .map(|m| {
                    // IPC ModelInfo.avg_latency_ms is already a mean. Dividing
                    // again by request_count would make frequent models look faster.
                    ModelStatus {
                        name: m.name.clone(),
                        format: m.format.clone(),
                        size_bytes: m.size_bytes,
                        loaded_at: m.loaded_at.clone(),
                        request_count: m.request_count,
                        avg_latency_ms: m.avg_latency_ms,
                        state: match m.state.as_str() {
                            "loading" => ModelState::Loading,
                            "ready" => ModelState::Ready,
                            "unloading" => ModelState::Unloading,
                            "error" => ModelState::Error,
                            // Unknown producer state is not serving-ready.
                            _ => ModelState::Error,
                        },
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
