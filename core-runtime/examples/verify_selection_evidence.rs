//! Offline operator utility: verify a pinned catalog, optionally match a
//! separately pinned workload and exact evidence key. No daemon connection.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use gg_core::models::integrity::open_nofollow;
use gg_core::models::selection_evidence::{EvidenceCatalog, EvidenceKey, MAX_CATALOG_BYTES};
use gg_core::models::selection_workload::{PinnedWorkload, MAX_WORKLOAD_BYTES};

fn read_bounded(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    let file = open_nofollow(path).map_err(|_| "cannot open regular input file")?;
    let mut bytes = Vec::new();
    file.take((cap + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read input file")?;
    if bytes.len() > cap {
        return Err("input file exceeds byte limit".into());
    }
    Ok(bytes)
}

fn verify() -> Result<String, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 && args.len() != 5 {
        return Err(
            "usage: verify_selection_evidence CATALOG PIN [KEY_JSON WORKLOAD_JSON WORKLOAD_PIN]"
                .into(),
        );
    }
    let pin = args[1].to_str().ok_or("expected digest must be UTF-8")?;
    let bytes = read_bounded(Path::new(&args[0]), MAX_CATALOG_BYTES)?;
    let catalog = EvidenceCatalog::from_pinned_bytes(&bytes, pin).map_err(|e| e.to_string())?;
    if args.len() == 2 {
        return Ok(format!(
            "Catalog pin and schema verified; {} records (not runtime acceptance)",
            catalog.len()
        ));
    }
    let key_bytes = read_bounded(Path::new(&args[2]), MAX_WORKLOAD_BYTES)?;
    let key: EvidenceKey =
        serde_json::from_slice(&key_bytes).map_err(|_| "invalid evidence key")?;
    let workload_bytes = read_bounded(Path::new(&args[3]), MAX_WORKLOAD_BYTES)?;
    let workload_pin = args[4].to_str().ok_or("workload digest must be UTF-8")?;
    let workload = PinnedWorkload::from_pinned_bytes(&workload_bytes, workload_pin)
        .map_err(|e| e.to_string())?;
    let record = catalog
        .lookup_for_workload(&key, &workload)
        .ok_or("no exact evidence match for verified workload")?;
    serde_json::to_string_pretty(&serde_json::json!({
        "offline_evidence_match": record,
        "runtime_qualified": false,
        "execution_authorized": false
    }))
    .map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    match verify() {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
