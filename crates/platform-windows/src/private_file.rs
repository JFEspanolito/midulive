//! Private, flushed, same-volume replacement for credential-bearing configuration.
use std::{
    fs::File,
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::{
    Win32::{
        Foundation::{GENERIC_WRITE, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, GetTokenInformation, PSECURITY_DESCRIPTOR,
            SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE,
            GetVolumeInformationByHandleW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
            MoveFileExW,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::{PCWSTR, PWSTR},
};

struct LocalMemory(*mut std::ffi::c_void);
impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: every instance owns one successful Win32 LocalAlloc-family allocation.
        unsafe {
            LocalFree(Some(HLOCAL(self.0)));
        }
    }
}

fn win_error(error: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(error.code().0 & 0xffff)
}

fn wide(value: &std::ffi::OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "File path contains a null character",
        ));
    }
    units.push(0);
    Ok(units)
}

fn user_sid() -> io::Result<String> {
    let mut raw = HANDLE::default();
    // SAFETY: valid process pseudo-handle and writable output handle.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }.map_err(win_error)?;
    // SAFETY: successful OpenProcessToken transfers exclusive ownership of this handle.
    let token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let mut length = 0;
    // SAFETY: size-only query, with a valid output length.
    let _ = unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            None,
            0,
            &mut length,
        )
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    // usize storage supplies TOKEN_USER's pointer alignment and the full requested capacity.
    let mut buffer = vec![0usize; (length as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: aligned buffer has at least length bytes; token remains alive.
    unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            length,
            &mut length,
        )
    }
    .map_err(win_error)?;
    // SAFETY: successful TokenUser query populated a TOKEN_USER and its pointed-to SID.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = PWSTR::null();
    // SAFETY: SID resides in the live query buffer; output is initialized by the API.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) }.map_err(win_error)?;
    let _allocation = LocalMemory(text.0.cast());
    // SAFETY: successful conversion returned a live, null-terminated UTF-16 string.
    unsafe { text.to_string() }.map_err(|_| io::Error::other("Invalid account SID"))
}

fn dacl_text(descriptor: PSECURITY_DESCRIPTOR) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: caller supplies a live security descriptor; output allocation is owned below.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
    }
    .map_err(win_error)?;
    let _allocation = LocalMemory(text.0.cast());
    // SAFETY: conversion produced a live, null-terminated string.
    unsafe { text.to_string() }.map_err(|_| io::Error::other("Invalid file security descriptor"))
}

fn file_dacl(file: &File) -> io::Result<String> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: file owns a live handle and the API allocates its output descriptor.
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    }
    .ok()
    .map_err(win_error)?;
    let _allocation = LocalMemory(descriptor.0);
    dacl_text(descriptor)
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        // Only the exclusively-created sibling is removed, never the destination.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Write with a protected DACL granting only the current process user and SYSTEM full access.
/// The DACL is attached at creation and verified before any data is written. Filesystems
/// without persistent ACLs fail closed. An unsuccessful write or rename preserves the target.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let destination = wide(path.as_os_str())?;
    let sid = user_sid()?;
    let sddl = wide(std::ffi::OsStr::new(&format!(
        "O:{sid}D:P(A;;FA;;;SY)(A;;FA;;;{sid})"
    )))?;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: null-terminated SDDL and valid descriptor output; allocation stays alive through creation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(win_error)?;
    let _allocation = LocalMemory(descriptor.0);
    let expected_dacl = dacl_text(descriptor)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let filename = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing file name"))?;
    let mut name = filename.to_os_string();
    name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary_path = path.with_file_name(name);
    let temporary_wide = wide(temporary_path.as_os_str())?;
    // CREATE_NEW refuses collisions, including pre-existing links, without modifying them.
    // SAFETY: all strings/attributes remain live for this call; no handle inheritance or sharing.
    let raw = unsafe {
        CreateFileW(
            PCWSTR(temporary_wide.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(win_error)?;
    let temporary = Temporary(temporary_path);
    // SAFETY: successful CreateFileW returned exclusive ownership; File closes it on every path.
    let mut file = unsafe { File::from_raw_handle(raw.0) };
    let mut flags = 0;
    // SAFETY: file owns the handle and flags is writable; all optional buffers are omitted.
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(file.as_raw_handle()),
            None,
            None,
            None,
            Some(&mut flags),
            None,
        )
    }
    .map_err(win_error)?;
    const FILE_PERSISTENT_ACLS: u32 = 0x8;
    if flags & FILE_PERSISTENT_ACLS == 0 || file_dacl(&file)? != expected_dacl {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Private file protection is unavailable",
        ));
    }
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    // Same-directory rename without COPY_ALLOWED preserves the newly created private DACL.
    // SAFETY: both null-terminated paths remain live; no destination delete is issued on failure.
    unsafe {
        MoveFileExW(
            PCWSTR(temporary_wide.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(win_error)?;
    drop(temporary);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "midulive-private-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    #[test]
    fn private_file_replaces_bytes_and_excludes_inherited_access() {
        let dir = TestDirectory::new();
        let path = dir.0.join("config.json");
        std::fs::write(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let dacl = file_dacl(&File::open(&path).unwrap()).unwrap();
        let sid = user_sid().unwrap();
        assert!(dacl.starts_with("D:P"));
        assert_eq!(dacl.matches("(A;").count(), 2);
        assert!(dacl.contains("(A;;FA;;;SY)"));
        assert!(dacl.contains(&format!("(A;;FA;;;{sid})")));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        // Scratch is retained for the parent to remove, never printed with configuration contents.
        eprintln!("private_file scratch: {}", dir.0.display());
    }

    #[test]
    fn private_file_failed_replacement_preserves_target_and_removes_temporary() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TestDirectory::new();
        let path = dir.0.join("config.json");
        std::fs::write(&path, b"old").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        drop(held);
        eprintln!("private_file scratch: {}", dir.0.display());
    }
}
