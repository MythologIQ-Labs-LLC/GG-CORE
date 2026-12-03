//! Offline operator utility: validate one selection evidence catalog
//! against an independently approved SHA-256 pin. No daemon connection.

use std::io::Read;
use std::process::ExitCode;

use gg_core::models::selection_evidence::{EvidenceCatalog, MAX_CATALOG_BYTES};

fn verify() -> Result<usize, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: verify_selection_evidence CATALOG EXPECTED_SHA256".into());
    }
    let pin = args[1].to_str().ok_or("expected digest must be UTF-8")?;
    let file = gg_core::models::integrity::open_nofollow(std::path::Path::new(&args[0]))
        .map_err(|_| "cannot open regular catalog")?;
    if !file.metadata().map_err(|_| "cannot stat catalog")?.is_file() {
        return Err("catalog must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take((MAX_CATALOG_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read catalog")?;
    EvidenceCatalog::from_pinned_bytes(&bytes, pin)
        .map(|catalog| catalog.len())
        .map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    match verify() {
        Ok(count) => {
            println!("Catalog pin and schema verified; {count} records (not runtime acceptance)");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
