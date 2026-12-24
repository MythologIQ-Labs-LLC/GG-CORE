//! Operating-system release probe for environment identity (sidecar of
//! `environment_identity.rs`). Kernel name, release and machine only: never
//! the host name or any user, serial or network identifier. Call only at
//! boot, before the syscall filter (`uname` is not on the seccomp allowlist).

/// `"<sysname> <release> <machine>"` from `uname(2)`.
#[cfg(unix)]
pub(super) fn os_release() -> Option<String> {
    // SAFETY: `utsname` is plain C data; a zeroed value is a valid
    // out-parameter, and `uname` either fills it or returns nonzero.
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut name) } != 0 {
        return None;
    }
    Some(format!(
        "{} {} {}",
        c_field(&name.sysname),
        c_field(&name.release),
        c_field(&name.machine)
    ))
}

#[cfg(unix)]
fn c_field(raw: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `"windows <major>.<minor>.<build>"` from `RtlGetVersion`, which, unlike
/// `GetVersionExW`, is not subject to application-manifest version lies.
#[cfg(windows)]
pub(super) fn os_release() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

    #[link(name = "ntdll", kind = "raw-dylib")]
    extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a properly sized, writable OSVERSIONINFOW whose size
    // field is set as the API requires; the call only writes into it.
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return None;
    }
    Some(format!(
        "windows {}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn os_release() -> Option<String> {
    None
}
