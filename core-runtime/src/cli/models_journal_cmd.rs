// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! `models switch-journal-archive --confirm`: offline recovery for a
//! saturated cold-switch journal (#137, WS2).
//!
//! Runs locally against the daemon's base path with the daemon **stopped**
//! (it takes the daemon's exclusive journal lock). It renames the journal to
//! a timestamped archive beside it and never deletes history. `--confirm`
//! is required because the archive is a replay boundary: IDs consumed in
//! the archived journal are no longer consumed by the next one.
//!
//! Exit codes: 0 archived, or nothing to archive; 1 refused (daemon
//! running, unsafe state path, missing `--confirm`, or an I/O error).

use crate::ipc::{archive_switch_journal, SwitchJournalArchive};

/// Dispatch with the argument list after the subcommand.
pub fn run_archive(rest: &[String]) -> i32 {
    if let Err(message) = parse_archive_args(rest) {
        eprintln!("models switch-journal-archive: {message}");
        eprintln!("Run 'GG-CORE help models' for usage.");
        return 1;
    }
    let base = match crate::config::try_load() {
        Ok(env) => env.base_path,
        Err(e) => {
            eprintln!("models switch-journal-archive: invalid configuration: {e}");
            return 1;
        }
    };
    match archive_switch_journal(&base) {
        Ok(report) => {
            print_report(&report);
            0
        }
        Err(e) => {
            eprintln!("models switch-journal-archive refused: {e}");
            1
        }
    }
}

/// Exactly one argument, `--confirm`.
pub fn parse_archive_args(rest: &[String]) -> Result<(), String> {
    match rest {
        [flag] if flag == "--confirm" => Ok(()),
        [] => Err("--confirm is required: archiving is a replay boundary".into()),
        _ => Err("unexpected arguments (only --confirm is accepted)".into()),
    }
}

fn print_report(report: &SwitchJournalArchive) {
    let Some(path) = &report.archived_to else {
        println!("archived: none (no switch journal)");
        return;
    };
    println!("archived: {}", path.display());
    match (report.records, report.damaged) {
        (Some(records), Some(damaged)) => {
            println!("records: {records}");
            println!("damaged_records: {damaged}");
        }
        _ => println!("records: unreadable (archived unchanged)"),
    }
    println!("next daemon start opens an empty switch journal");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn confirm_is_required_and_nothing_else_is_accepted() {
        assert!(parse_archive_args(&argv(&["--confirm"])).is_ok());
        assert!(parse_archive_args(&argv(&[])).is_err());
        assert!(parse_archive_args(&argv(&["--confirm", "--force"])).is_err());
        assert!(parse_archive_args(&argv(&["--yes"])).is_err());
    }

    #[test]
    fn missing_confirm_refuses_before_touching_state() {
        assert_eq!(run_archive(&argv(&[])), 1);
    }
}
