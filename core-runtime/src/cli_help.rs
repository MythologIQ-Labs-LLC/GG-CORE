//! Long help text for the `models` and `config` subcommands (Section 4
//! Razor sidecar of `cli_parser.rs`).

pub(super) fn print_models_help() {
    eprintln!("{MODELS_HELP}");
}

const MODELS_HELP: &str = "GG-CORE models - Manage models

USAGE:
    GG-CORE models <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
    list [--json]         List loaded models (ID and HANDLE columns)
    load <path> [--id ID] [--artifact-manifest P --artifact-sha256 H]
                          Load a model (authenticated; base-path relative).
                          With a pin, P is a base-path-relative inventory
                          and H the SHA-256 of its bytes: the load is refused
                          unless the set verifies and names these weights
    adaptive-status [--json]
                          Read-only adaptive tier status (authenticated;
                          needs adaptive_status_v1)
    unload <id> [--wait-ms N]  Unload; optionally wait for its memory release
    switch <from_id> <expected_handle> <to_path> <to_id>
           [--wait-ms N] [--operation-id HEX64]
           [--artifact-manifest P --artifact-sha256 H]
                          Cold switch (authenticated): stop new requests to
                          <from_id>, wait up to N ms (1..=120000, default
                          30000) for in-flight ones to finish (else refuse;
                          the source keeps serving), unload it, load
                          <to_path> as <to_id>; on failure the source is
                          restored from its verified bytes. Prints the
                          operation ID first, then polls until done.
    switch-status <operation_id> [--wait-ms N]
                          Read a switch's status (poll up to N ms)
    switch-journal-archive --confirm
                          Offline (daemon stopped): archive a saturated switch
                          journal beside it; never deletes history. Replay
                          boundary: archived operation IDs are released.
    select --task T [--prefer-degraded P] [--require-streaming] [--allow ID]...
           [--quality-floor-bps N] [--max-model-memory-bytes N]
           [--max-estimated-total-ms N] [--json]
                          Explain the daemon's advisory model choice for task T
                          (text_generation|embedding|classification); P is
                          fastest_eligible|prefer_ready_resident|
                          require_ready_resident. Read-only: loads nothing.

EXIT CODES (unload --wait-ms):
    0  Memory released
    1  Unload/auth/protocol failure
    3  Connection failure
    4  Release still pending after wait

EXIT CODES (switch, switch-status):
    0  loaded_unverified: target registered (readiness NOT verified)
    1  refused (source still serving, e.g. drain timed out), or a
       protocol/auth error
    3  connection failure, or still running when the client stopped waiting
    4  release_pending: source unloaded, target not loaded (no model serves;
       only if an earlier unloaded instance of the source is still releasing)
    5  rolled_back_unverified: target failed, source restored
    6  rollback_failed: target failed and the source was not restored
    7  unknown: verify loaded models (e.g. interrupted by a daemon restart)

EXIT CODES (select):
    0  Trace received (also when its action is a refusal)
    1  Error reply, protocol/auth failure, or daemon lacks selection_trace_v1
    2  Usage error
    3  Connection failure

OPTIONS:
    --json         Output in JSON format (list, select, adaptive-status)

ENVIRONMENT:
    CORE_AUTH_TOKEN  Shared token for authenticated load/unload/switch/select
";

pub(super) fn print_config_help() {
    eprintln!(
        "GG-CORE config - Manage configuration

USAGE:
    GG-CORE config <SUBCOMMAND>

SUBCOMMANDS:
    show           Show current configuration
    validate       Validate configuration file
    defaults       Show default configuration
"
    );
}
