//! Windows specifics for the switch journal (sidecar of
//! `switch_journal_store_os.rs`), using only the `windows-sys` features the
//! crate already enables (`Win32_Foundation`, `Win32_Security`,
//! `Win32_Storage_FileSystem`, `Win32_System_Threading`).
//!
//! - The state directory is created with a *protected* DACL holding a single
//!   inheritable ACE: full access for the process user's SID. Parent ACEs
//!   are not inherited, and files created inside inherit owner-only access.
//! - The startup compaction renames with `MoveFileExW(REPLACE_EXISTING |
//!   WRITE_THROUGH)`, which returns only after the move reached the disk.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    AddAccessAllowedAceEx, GetLengthSid, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    TokenUser, ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SE_DACL_PROTECTED,
    TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, MoveFileExW, FILE_ALL_ACCESS, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `SECURITY_DESCRIPTOR_REVISION` (its `System_SystemServices` feature is
/// not enabled, and must not be added for this).
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

fn check(ok: i32) -> io::Result<()> {
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The process user's `TOKEN_USER`, in an 8-byte-aligned buffer.
fn token_user() -> io::Result<Vec<u64>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: valid out-pointer; GetCurrentProcess is a pseudo-handle.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    let mut needed = 0u32;
    // SAFETY: the documented size query (null buffer, zero length).
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let len = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
    // SAFETY: `buf` holds `len` writable bytes, aligned for TOKEN_USER.
    let got =
        unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut needed) };
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    check(got)?;
    Ok(buf)
}

/// A DACL with one inheritable full-access ACE for `sid`.
fn owner_only_acl(sid: PSID) -> io::Result<Vec<u64>> {
    // SAFETY: `sid` points into a live TOKEN_USER buffer.
    let sid_len = unsafe { GetLengthSid(sid) } as usize;
    let bytes = std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>() + sid_len
        - std::mem::size_of::<u32>();
    let mut acl = vec![0u64; bytes.div_ceil(8)];
    let pacl = acl.as_mut_ptr().cast::<ACL>();
    let len = u32::try_from(acl.len() * 8).unwrap_or(u32::MAX);
    let inherit = CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE;
    // SAFETY: `pacl` addresses `len` writable bytes; `sid` is valid.
    check(unsafe { InitializeAcl(pacl, len, ACL_REVISION) })?;
    // SAFETY: as above; the ACL was sized for exactly this ACE.
    check(unsafe { AddAccessAllowedAceEx(pacl, ACL_REVISION, inherit, FILE_ALL_ACCESS, sid) })?;
    Ok(acl)
}

/// Create `dir` with a protected, owner-only DACL.
pub(super) fn create_owner_only_dir(dir: &Path) -> io::Result<()> {
    let user = token_user()?;
    // SAFETY: GetTokenInformation(TokenUser) wrote a TOKEN_USER at the start.
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut acl = owner_only_acl(sid)?;
    let mut sd = SECURITY_DESCRIPTOR::default();
    let psd: PSECURITY_DESCRIPTOR = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
    let pacl = acl.as_mut_ptr().cast::<ACL>();
    // SAFETY: `sd` and `acl` outlive every call below, including the create.
    unsafe {
        check(InitializeSecurityDescriptor(
            psd,
            SECURITY_DESCRIPTOR_REVISION,
        ))?;
        check(SetSecurityDescriptorDacl(psd, 1, pacl, 0))?;
        check(SetSecurityDescriptorControl(
            psd,
            SE_DACL_PROTECTED,
            SE_DACL_PROTECTED,
        ))?;
    }
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: psd,
        bInheritHandle: 0,
    };
    let path = wide(dir);
    // SAFETY: NUL-terminated wide path; `attrs` points at the live `sd`.
    check(unsafe { CreateDirectoryW(path.as_ptr(), &attrs) })
}

/// Replace `to` with `from`, returning only once the move is on disk.
pub(super) fn move_replace_write_through(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    // SAFETY: both paths are NUL-terminated wide strings that outlive the call.
    check(unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) })
}
