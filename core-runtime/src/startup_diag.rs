//! Startup diagnostics printed by `serve` before any model work (#184).

/// Enables the opt-in stop-stage trace and reports the inherited OpenMP wait
/// policy as a closed category and origin, never its value (#184 R3).
pub(crate) fn report() {
    // #184: opt-in stop-stage trace (GG_CORE_STOP_TRACE=1), stderr only.
    if gg_core::telemetry::stop_trace::init_from_env() {
        eprintln!("Stop-stage trace: enabled (gg_core::stop JSON lines on stderr)");
    }
    eprintln!("{}", gg_core::telemetry::omp_policy::describe_from_env());
}
