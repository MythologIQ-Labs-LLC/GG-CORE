//! Offline schema compilation / completed-output validation, no inference.
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use gg_core::engine::structured::{StructuredContract, MAX_OUTPUT_BYTES, MAX_SCHEMA_BYTES};
use gg_core::models::integrity::open_nofollow;

fn read(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    let file = open_nofollow(path).map_err(|_| "cannot open input file")?;
    let mut bytes = Vec::new();
    file.take((cap + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read input")?;
    if bytes.len() > cap {
        return Err("input exceeds byte limit".into());
    }
    Ok(bytes)
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !(1..=2).contains(&args.len()) {
        return Err("usage: inspect_structured_contract SCHEMA [OUTPUT]".into());
    }
    let schema = read(Path::new(&args[0]), MAX_SCHEMA_BYTES)?;
    let contract = StructuredContract::compile(&schema).map_err(|e| e.to_string())?;
    if args.len() == 2 {
        let output = read(Path::new(&args[1]), MAX_OUTPUT_BYTES)?;
        contract
            .validate_output(&output)
            .map_err(|e| e.to_string())?;
        println!("Complete JSON matches supported schema (not a security or inference receipt)");
    } else {
        print!("{}", contract.gbnf());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
