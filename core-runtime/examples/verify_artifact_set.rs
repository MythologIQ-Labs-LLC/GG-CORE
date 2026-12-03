//! Verify an operator-approved artifact inventory without loading models.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gg_core::models::artifact_set::{verify_artifact_set, MAX_ARTIFACT_MANIFEST_BYTES};
use gg_core::models::{integrity::open_nofollow, ModelLoader};

fn verify() -> Result<String, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        return Err("usage: verify_artifact_set ROOT MANIFEST EXPECTED_SHA256".into());
    }
    let pin = args[2].to_str().ok_or("expected digest must be UTF-8")?;
    let file = open_nofollow(Path::new(&args[1])).map_err(|_| "cannot open manifest")?;
    let mut bytes = Vec::new();
    file.take((MAX_ARTIFACT_MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read manifest")?;
    let loader = ModelLoader::new(PathBuf::from(&args[0]));
    verify_artifact_set(&loader, &bytes, pin).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    match verify() {
        Ok(digest) => {
            println!("Artifact inventory verified: {digest}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
