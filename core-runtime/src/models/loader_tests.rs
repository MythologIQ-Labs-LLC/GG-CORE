//! Unit tests for lexical path normalization and allowlist validation.

use super::*;

#[test]
fn test_normalize_path() {
    assert_eq!(
        normalize_path(Path::new("/var/models/ok.bin")).unwrap(),
        PathBuf::from("/var/models/ok.bin")
    );
    assert_eq!(
        normalize_path(Path::new("/var/models/../tokenizers/ok.json")).unwrap(),
        PathBuf::from("/var/tokenizers/ok.json")
    );
    assert_eq!(
        normalize_path(Path::new("relative/../path")).unwrap(),
        PathBuf::from("path")
    );
    // Traversal above root should fail
    assert_eq!(normalize_path(Path::new("/../etc/passwd")), None);
    // Traversal above relative should fail
    assert_eq!(normalize_path(Path::new("../../etc/passwd")), None);
}

#[test]
fn test_validate_path() {
    let loader = ModelLoader::new(PathBuf::from("/base"));

    // Valid paths within allowed directories
    assert!(loader.validate_path("models/model1.bin").is_ok());
    assert!(loader.validate_path("tokenizers/tok1.json").is_ok());

    // Allowed paths using safe traversals
    assert!(loader
        .validate_path("models/../tokenizers/tok1.json")
        .is_ok());

    // Invalid paths (outside allowed directories)
    assert!(loader.validate_path("other/file.bin").is_err());
    assert!(loader.validate_path("../models.bin").is_err());

    // Dangerous traversal attempts
    assert!(loader.validate_path("models/../../etc/passwd").is_err());
    assert!(loader.validate_path("../../../etc/shadow").is_err());

    // NUL-byte injection is rejected at the seam (FFI truncation class).
    assert!(loader
        .validate_path("models/test\0../../etc/passwd")
        .is_err());
}

#[test]
fn mapped_regular_file_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join("models");
    std::fs::create_dir(&models).unwrap();
    std::fs::write(models.join("fixture.bin"), b"model bytes").unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    let path = loader.validate_path("models/fixture.bin").unwrap();
    let mapped = loader.load_mapped(&path).unwrap();
    assert_eq!(mapped.as_bytes(), b"model bytes");
    assert_eq!(mapped.len(), 11);
    assert!(!mapped.is_empty());
}

#[test]
fn mapped_directory_is_refused_by_custody() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("models/fixture.bin")).unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    let path = loader.validate_path("models/fixture.bin").unwrap();
    let error = loader.load_mapped(&path).err().expect("directory refused");
    assert!(matches!(&error, LoadError::Io(_)));
    assert!(
        error.to_string().contains("regular file"),
        "directory custody diagnostic missing: {error}"
    );
}

#[test]
fn mapped_missing_file_preserves_io_kind() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    let path = loader.validate_path("models/absent.bin").unwrap();
    let error = loader
        .load_mapped(&path)
        .err()
        .expect("missing file refused");
    match error {
        LoadError::Io(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn mapped_file_removed_after_validation_preserves_io_kind() {
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join("models");
    std::fs::create_dir(&models).unwrap();
    let file = models.join("removed.bin");
    std::fs::write(&file, b"model bytes").unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    let path = loader.validate_path("models/removed.bin").unwrap();
    std::fs::remove_file(file).unwrap();
    let error = loader
        .load_mapped(&path)
        .err()
        .expect("removed file refused");
    match error {
        LoadError::Io(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        other => panic!("unexpected error: {other}"),
    }
}

#[cfg(unix)]
mod mapped_fifo {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    const CHILD_ROOT: &str = "GG_CORE_TEST_MAPPED_FIFO_CHILD";
    const REACHED: &str = "MAPPED_OPEN_REACHED";
    const REFUSED: &str = "MAPPED_NONREGULAR_REFUSED";

    #[test]
    fn child() {
        let Some(root) = std::env::var_os(CHILD_ROOT) else {
            return;
        };
        let root = PathBuf::from(root);
        std::fs::create_dir(root.join("models")).unwrap();
        let path = root.join("models/fixture.bin");
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a valid live C string in a private temporary root.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let loader = ModelLoader::new(root);
        let validated = loader.validate_path("models/fixture.bin").unwrap();
        println!("{REACHED}");
        std::io::stdout().flush().unwrap();
        let error = loader.load_mapped(&validated).err().expect("FIFO refused");
        assert!(matches!(&error, LoadError::Io(_)));
        assert!(error.to_string().contains("regular file"), "{error}");
        println!("{REFUSED}");
        std::io::stdout().flush().unwrap();
    }

    fn wait_bounded(child: &mut Child) -> Option<ExitStatus> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("poll mapped FIFO child") {
                return Some(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().expect("reap mapped FIFO child");
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn public_mapping_refuses_fifo_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("child.log");
        let module = module_path!().split_once("::").unwrap().1;
        let child_name = format!("{module}::child");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", child_name.as_str(), "--nocapture"])
            .env(CHILD_ROOT, dir.path())
            .stdout(Stdio::from(std::fs::File::create(&log).unwrap()))
            .spawn()
            .expect("start mapped FIFO child");
        let status = wait_bounded(&mut child);
        let output = std::fs::read_to_string(&log).unwrap();
        assert!(
            output.lines().any(|line| line.contains(REACHED)),
            "{output}"
        );
        assert!(
            status.is_some_and(|status| status.success()),
            "mapping FIFO blocked or child failed: {output}"
        );
        assert!(
            output.lines().any(|line| line.contains(REFUSED)),
            "{output}"
        );
    }
}
