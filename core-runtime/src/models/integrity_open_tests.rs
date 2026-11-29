//! Bounded, mutation-sensitive controls for the actual post-precheck open.

use super::*;
use std::ffi::CString;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CHILD_PATH: &str = "GG_CORE_TEST_INTEGRITY_FIFO_CHILD";
const REACHED: &str = "OPEN_SEAM_REACHED";
const REFUSED: &str = "NONREGULAR_REFUSED";

fn replace_with_fifo(path: &Path) {
    assert!(std::fs::symlink_metadata(path).unwrap().is_file());
    std::fs::remove_file(path).unwrap();
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a valid, live C string in the parent's temporary directory.
    let result = unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    assert_eq!(result, 0, "mkfifo: {}", io::Error::last_os_error());
}

#[test]
fn fifo_open_seam_child() {
    let Some(path) = std::env::var_os(CHILD_PATH) else {
        return;
    };
    let dir = tempfile::tempdir_in(path).unwrap();
    let path = dir.path().join("model.gguf");
    std::fs::write(&path, b"regular").unwrap();
    replace_with_fifo(&path);
    println!("{REACHED}");
    io::stdout().flush().unwrap();
    // Directly exercise the production open below the precheck.
    let error = open_checked(&path).unwrap_err().to_string();
    assert!(error.contains("regular file"), "{error}");
    assert!(open_nofollow(&path).is_err());
    println!("{REFUSED}");
    io::stdout().flush().unwrap();
}

fn wait_bounded(child: &mut Child) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().expect("poll FIFO child") {
            return Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().expect("reap FIFO child");
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn replacement_fifo_is_refused_at_actual_open_seam() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("child.log");
    // libtest's exact test names omit the leading crate name.
    let module = module_path!().split_once("::").unwrap().1;
    let child_name = format!("{module}::fifo_open_seam_child");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", child_name.as_str(), "--nocapture"])
        .env(CHILD_PATH, dir.path())
        .stdout(Stdio::from(File::create(&log).unwrap()))
        .spawn()
        .expect("start FIFO child");
    let status = wait_bounded(&mut child);
    let output = std::fs::read_to_string(&log).unwrap();
    assert!(
        output.lines().any(|line| line.contains(REACHED)),
        "child did not exercise production open seam: {output}"
    );
    assert!(
        status.is_some_and(|status| status.success()),
        "FIFO open blocked or child failed: {output}"
    );
    assert!(
        output.lines().any(|line| line.contains(REFUSED)),
        "nonregular refusal was not observed: {output}"
    );
}
