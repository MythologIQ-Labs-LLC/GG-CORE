//! Build-time environment facts for #50 environment identity: the exact
//! target triple and the locked versions of the native/inference
//! dependencies (llama.cpp bindings, candle, tokenizers). Versions come from
//! this package's own `Cargo.lock`; a consumer build without it reports
//! `unlocked`, never a guess.

const PACKAGES: &[&str] = &[
    "llama-cpp-2",
    "llama-cpp-sys-2",
    "candle-core",
    "candle-onnx",
    "tokenizers",
];

pub fn emit() {
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    println!("cargo:rustc-env=GG_CORE_TARGET_TRIPLE={target}");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let lock = std::path::Path::new(&dir).join("Cargo.lock");
    if lock.is_file() {
        println!("cargo:rerun-if-changed={}", lock.display());
    }
    let text = std::fs::read_to_string(&lock).unwrap_or_default();
    println!(
        "cargo:rustc-env=GG_CORE_LOCKED_DEPS={}",
        locked_versions(&text)
    );
}

/// `name=version` pairs in `PACKAGES` order, `;`-separated; several locked
/// versions of one package are `|`-joined; absent packages are `unlocked`.
fn locked_versions(lock: &str) -> String {
    PACKAGES
        .iter()
        .map(|name| {
            let versions = versions_of(lock, name);
            if versions.is_empty() {
                format!("{name}=unlocked")
            } else {
                format!("{name}={}", versions.join("|"))
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn versions_of(lock: &str, name: &str) -> Vec<String> {
    let wanted = format!("name = \"{name}\"");
    let mut lines = lock.lines();
    let mut found = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim() != wanted {
            continue;
        }
        let version = lines
            .next()
            .and_then(|next| next.trim().strip_prefix("version = \""))
            .and_then(|rest| rest.strip_suffix('"'));
        if let Some(version) = version {
            found.push(version.to_string());
        }
    }
    found
}
