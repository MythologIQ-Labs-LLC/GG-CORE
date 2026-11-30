// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Models CLI subcommand: list.
//!
//! Connects to a running GG-CORE server via IPC and displays
//! the list of currently loaded models.

use crate::cli::CliIpcClient;
use crate::ipc::protocol::ModelsListResponse;

/// Run `models list`, connecting via IPC at `socket_path`.
///
/// `json` prints the raw `ModelsListResponse` as pretty JSON (B-41, #106).
/// Requires CORE_AUTH_TOKEN. Exit codes: 0 success, 1 auth/protocol
/// refusal, 3 connection failure.
pub async fn run_list(socket_path: &str, json: bool) -> i32 {
    let client = CliIpcClient::new(socket_path.to_string());
    match client.get_models_authenticated().await {
        Ok(response) => {
            if json {
                match serde_json::to_string_pretty(&response) {
                    Ok(s) => println!("{}", s),
                    Err(e) => {
                        eprintln!("JSON encode error: {}", e);
                        return 1;
                    }
                }
            } else {
                print_models(&response);
            }
            0
        }
        Err(e @ (crate::cli::CliError::ConnectionFailed(_) | crate::cli::CliError::Timeout)) => {
            eprintln!("Error connecting to GG-CORE server: {}", e);
            eprintln!("Is the server running? Check GG_CORE_SOCKET_PATH.");
            3
        }
        Err(e) => {
            eprintln!("Error listing models: {}", e);
            1
        }
    }
}

/// Width of the table rules (historical 84 plus the HANDLE/ID columns).
const TABLE_WIDTH: usize = 108;

/// Format and print a `ModelsListResponse` to stdout.
pub fn print_models(response: &ModelsListResponse) {
    print!("{}", format_models(response));
}

/// The `models list` table. WS2: HANDLE and ID (the `models switch`
/// arguments) are appended after the historical columns, which keep their
/// positions; ID is `-` when the daemon did not disclose it.
pub fn format_models(response: &ModelsListResponse) -> String {
    use std::fmt::Write;
    if response.models.is_empty() {
        return "No models currently loaded.
"
        .to_string();
    }
    let mut out = String::new();
    let rule = "-".repeat(TABLE_WIDTH);
    let _ = writeln!(
        out,
        "{:<30} {:<12} {:>14} {:>12} {:>12} {:>10}  {}",
        "NAME", "STATE", "MEMORY (MB)", "REQUESTS", "AVG LAT (ms)", "HANDLE", "ID"
    );
    let _ = writeln!(out, "{rule}");
    for m in &response.models {
        let _ = writeln!(
            out,
            "{:<30} {:<12} {:>14} {:>12} {:>12.1} {:>10}  {}",
            truncate(&m.name, 29),
            truncate(&m.state, 11),
            m.memory_bytes / (1024 * 1024),
            m.request_count,
            m.avg_latency_ms,
            m.handle_id,
            m.model_id.as_deref().unwrap_or("-"),
        );
    }
    let total_mb = response.total_memory_bytes / (1024 * 1024);
    let _ = writeln!(out, "{rule}");
    let count = response.models.len();
    let _ = writeln!(
        out,
        "Total memory: {total_mb} MB  |  {count} model(s) loaded"
    );
    out
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    // Model names may be UTF-8; a byte limit must not split a codepoint.
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::ModelInfo;

    fn make_model(name: &str, state: &str, memory_mb: u64, requests: u64, lat: f64) -> ModelInfo {
        ModelInfo {
            handle_id: 1,
            model_id: Some(format!("{name}-id")),
            name: name.to_string(),
            format: "gguf".to_string(),
            size_bytes: memory_mb * 1024 * 1024,
            memory_bytes: memory_mb * 1024 * 1024,
            state: state.to_string(),
            request_count: requests,
            avg_latency_ms: lat,
            loaded_at: "2026-02-22T00:00:00Z".to_string(),
            capabilities: vec![],
        }
    }

    #[test]
    fn test_print_models_empty() {
        let response = ModelsListResponse {
            models: vec![],
            total_memory_bytes: 0,
        };
        // Smoke-test: must not panic.
        print_models(&response);
    }

    #[test]
    fn test_print_models_with_entries() {
        let response = ModelsListResponse {
            models: vec![
                make_model("qwen2.5-0.5b", "ready", 512, 100, 42.5),
                make_model("phi-3-mini", "loading", 1024, 0, 0.0),
            ],
            total_memory_bytes: 1536 * 1024 * 1024,
        };
        // Smoke-test: must not panic.
        print_models(&response);
    }

    #[test]
    fn test_print_models_truncates_long_names() {
        let long_name = "a".repeat(50);
        let response = ModelsListResponse {
            models: vec![make_model(&long_name, "ready", 256, 10, 5.0)],
            total_memory_bytes: 256 * 1024 * 1024,
        };
        // Must not panic with long model name.
        print_models(&response);
    }

    /// WS2: the operator can read `expected_handle` and `from_id` for
    /// `models switch` from the text table; the leading columns are unchanged.
    #[test]
    fn list_table_shows_handle_and_model_id() {
        let response = ModelsListResponse {
            models: vec![make_model("qwen2.5-0.5b", "ready", 512, 100, 42.5)],
            total_memory_bytes: 512 * 1024 * 1024,
        };
        let table = format_models(&response);
        let mut lines = table.lines();
        let header = lines.next().unwrap();
        assert!(header.starts_with("NAME") && header.contains("AVG LAT (ms)"));
        assert!(header.trim_end().ends_with("HANDLE  ID"), "{header}");
        let row = lines.nth(1).unwrap();
        assert!(row.starts_with("qwen2.5-0.5b"), "{row}");
        assert!(row.trim_end().ends_with("1  qwen2.5-0.5b-id"), "{row}");
        let mut anonymous = response.clone();
        anonymous.models[0].model_id = None;
        let row = format_models(&anonymous)
            .lines()
            .nth(2)
            .unwrap()
            .to_string();
        assert!(row.trim_end().ends_with("1  -"), "{row}");
    }

    #[test]
    fn test_truncate_short_string() {
        assert_eq!(truncate("hello", 10), "hello");
    }

    #[test]
    fn test_truncate_exact_length() {
        assert_eq!(truncate("hello", 5), "hello");
    }

    #[test]
    fn test_truncate_long_string() {
        assert_eq!(truncate("hello world", 5), "hello");
    }

    #[tokio::test]
    async fn test_run_list_connection_failure_returns_3() {
        let code = run_list("/nonexistent/gg-core-test.sock", false).await;
        assert_eq!(code, 3, "should return exit code 3 on connection failure");
    }

    #[test]
    fn unicode_model_names_do_not_panic_at_byte_boundaries() {
        let name = "模型🚀one";
        assert_eq!(truncate(name, 1), "");
        assert_eq!(truncate(name, 3), "模");
        assert_eq!(truncate(name, 7), "模型");
        let response = ModelsListResponse {
            models: vec![make_model(&name.repeat(10), "ready", 256, 1, 1.0)],
            total_memory_bytes: 256 * 1024 * 1024,
        };
        print_models(&response);
    }
}
