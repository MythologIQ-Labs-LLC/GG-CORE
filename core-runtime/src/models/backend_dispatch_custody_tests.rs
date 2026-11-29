//! Regular-file custody on the manifest-free GGUF path (#50). Found by the
//! packaged custody probe (WS3, cus-ws3-4d73795f): a directory named
//! `m.gguf` and a non-GGUF file reached llama.cpp, which refused them only
//! as "null result from llama cpp"; a FIFO there would reach its `fopen`.

use super::load_model_dispatch;

fn fresh_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("gg_core_custody_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn message(path: &std::path::Path) -> String {
    match load_model_dispatch(path, "m") {
        Ok(_) => panic!("{} must be refused", path.display()),
        Err(e) => e.to_string(),
    }
}

#[test]
fn manifest_free_directory_is_refused_by_custody_before_backend() {
    let dir = fresh_dir("dir");
    std::fs::create_dir(dir.join("m.gguf")).unwrap();
    let msg = message(&dir.join("m.gguf"));
    assert!(msg.contains("regular file"), "{msg}");
    assert!(
        !msg.contains("not compiled in"),
        "reached the backend: {msg}"
    );
}

#[cfg(unix)]
#[test]
fn manifest_free_fifo_is_refused_without_blocking() {
    use std::os::unix::ffi::OsStrExt;
    let dir = fresh_dir("fifo");
    let path = dir.join("m.gguf");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid NUL-terminated path; mkfifo has no other preconditions.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let msg = message(&path);
    assert!(msg.contains("regular file"), "{msg}");
}

#[cfg(windows)]
#[test]
fn manifest_free_final_symlink_is_refused_before_backend() {
    let dir = fresh_dir("link");
    std::fs::write(dir.join("real.gguf"), b"GGUF").unwrap();
    std::os::windows::fs::symlink_file(dir.join("real.gguf"), dir.join("m.gguf"))
        .expect("symlink privilege is required for this custody test");
    let msg = message(&dir.join("m.gguf"));
    assert!(msg.contains("reparse point"), "{msg}");
}
