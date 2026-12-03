//! CUDA architecture list for native GGUF CUDA builds (`gguf-cuda`).
//!
//! llama-cpp-sys-2 forwards every `CMAKE_*` environment variable to llama.cpp's
//! CMake build, so `CMAKE_CUDA_ARCHITECTURES` selects the device code that
//! ships. A dependency's build script cannot be configured from this one, so
//! the release setting is an environment contract:
//!
//! * `GG_CORE_RELEASE_CUDA=1` makes a `gguf-cuda` build refuse unless
//!   `CMAKE_CUDA_ARCHITECTURES` equals [`RELEASE_CUDA_ARCHITECTURES`] exactly
//!   (llama.cpp's CUDA 12.9 default list, which includes `120a-real`
//!   Blackwell device code, pinned so it no longer depends on the toolkit).
//! * Otherwise any syntactically valid list, or none (llama.cpp's
//!   toolkit-dependent default), is accepted for development.
//!
//! The effective value is recorded as `GG_CORE_CUDA_ARCHITECTURES` for the
//! environment identity. llama-cpp-sys-2 does not rerun on `CMAKE_*` changes,
//! so release builds must start from a clean `llama-cpp-sys-2` build.

/// Pinned release list (llama.cpp ggml-cuda default for CUDA >= 12.9).
pub const RELEASE_CUDA_ARCHITECTURES: &str =
    "50-virtual;61-virtual;70-virtual;75-virtual;80-virtual;86-real;89-real;90-virtual;120a-real;121a-real";

pub fn emit() {
    println!("cargo:rerun-if-env-changed=CMAKE_CUDA_ARCHITECTURES");
    println!("cargo:rerun-if-env-changed=GG_CORE_RELEASE_CUDA");
    let cuda = std::env::var_os("CARGO_FEATURE_GGUF_CUDA").is_some();
    let release = std::env::var("GG_CORE_RELEASE_CUDA").is_ok_and(|v| v == "1");
    let requested = std::env::var("CMAKE_CUDA_ARCHITECTURES").ok();
    match cuda_architectures(cuda, release, requested.as_deref()) {
        Ok(value) => println!("cargo:rustc-env=GG_CORE_CUDA_ARCHITECTURES={value}"),
        Err(reason) => panic!("{reason}"),
    }
}

/// The identity string for this build, or why the build must refuse.
pub fn cuda_architectures(
    cuda: bool,
    release: bool,
    requested: Option<&str>,
) -> Result<String, String> {
    if !cuda {
        return Ok("not-compiled".into());
    }
    let canonical = requested.map(canonical_list).transpose()?;
    match (release, canonical) {
        (true, Some(list)) if list == RELEASE_CUDA_ARCHITECTURES => Ok(list),
        (true, _) => Err(format!(
            "GG_CORE_RELEASE_CUDA=1 requires CMAKE_CUDA_ARCHITECTURES={RELEASE_CUDA_ARCHITECTURES}"
        )),
        (false, Some(list)) => Ok(list),
        (false, None) => Ok("llama.cpp-default".into()),
    }
}

/// Trimmed, `;`-joined list; each entry is `native`, `all`, `all-major`, or
/// `<digits>[a|f][-real|-virtual]`.
fn canonical_list(raw: &str) -> Result<String, String> {
    let entries: Vec<&str> = raw.split(';').map(str::trim).collect();
    if entries.iter().all(|entry| valid_entry(entry)) {
        Ok(entries.join(";"))
    } else {
        Err(format!("invalid CMAKE_CUDA_ARCHITECTURES value {raw:?}"))
    }
}

fn valid_entry(entry: &str) -> bool {
    if matches!(entry, "native" | "all" | "all-major") {
        return true;
    }
    let base = entry
        .strip_suffix("-real")
        .or_else(|| entry.strip_suffix("-virtual"))
        .unwrap_or(entry);
    let digits = base.strip_suffix(['a', 'f']).unwrap_or(base);
    !digits.is_empty() && digits.len() <= 4 && digits.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_cuda_builds_record_not_compiled() {
        assert_eq!(
            cuda_architectures(false, true, None).as_deref(),
            Ok("not-compiled")
        );
    }

    #[test]
    fn development_builds_accept_default_or_valid_lists() {
        assert_eq!(
            cuda_architectures(true, false, None).as_deref(),
            Ok("llama.cpp-default")
        );
        assert_eq!(
            cuda_architectures(true, false, Some(" 89-real ; 120a-real")).as_deref(),
            Ok("89-real;120a-real")
        );
        assert!(cuda_architectures(true, false, Some("native")).is_ok());
        for bad in ["", "sm_89", "89-fake", "12345", "89;;90", "a-real"] {
            assert!(cuda_architectures(true, false, Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn release_builds_require_the_pinned_list() {
        let pinned = Some(RELEASE_CUDA_ARCHITECTURES);
        assert_eq!(
            cuda_architectures(true, true, pinned).as_deref(),
            Ok(RELEASE_CUDA_ARCHITECTURES)
        );
        assert!(RELEASE_CUDA_ARCHITECTURES.contains("120a-real"));
        for other in [None, Some("native"), Some("89-real;120a-real")] {
            assert!(cuda_architectures(true, true, other).is_err(), "{other:?}");
        }
    }
}
