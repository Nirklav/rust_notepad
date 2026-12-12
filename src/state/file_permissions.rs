use std::fs::{self, Metadata};
use std::io;
use std::path::Path;

#[cfg(not(windows))]
pub(crate) fn preserve_permissions(_: &Path, staged: &Path, metadata: &Metadata) -> io::Result<()> {
    fs::set_permissions(staged, metadata.permissions())
}

#[cfg(windows)]
pub(crate) fn preserve_permissions(
    existing: &Path,
    staged: &Path,
    metadata: &Metadata,
) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use winapi::shared::winerror::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
    };
    use winapi::um::winnt::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    #[link(name = "advapi32")]
    extern "system" {
        fn GetFileSecurityW(
            file: *const u16,
            information: u32,
            descriptor: PSECURITY_DESCRIPTOR,
            length: u32,
            needed: *mut u32,
        ) -> i32;
        fn SetFileSecurityW(
            file: *const u16,
            information: u32,
            descriptor: PSECURITY_DESCRIPTOR,
        ) -> i32;
    }

    if metadata.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The note is read-only",
        ));
    }
    let existing = fs::canonicalize(existing)?;
    let staged = fs::canonicalize(staged)?;
    let existing: Vec<u16> = existing.as_os_str().encode_wide().chain([0]).collect();
    let staged: Vec<u16> = staged.as_os_str().encode_wide().chain([0]).collect();

    // Query the descriptor length before requesting the discretionary ACL.
    let mut length = 0;
    unsafe {
        GetFileSecurityW(
            existing.as_ptr(),
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            0,
            &mut length,
        )
    };
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => return Ok(()),
        Some(ERROR_INSUFFICIENT_BUFFER) if length > 0 => (),
        _ => return Err(error),
    }

    // A u32 buffer supplies the required alignment for a self-relative descriptor.
    let mut descriptor = vec![0u32; (length as usize).div_ceil(4)];
    let descriptor = descriptor.as_mut_ptr().cast();
    if unsafe {
        GetFileSecurityW(
            existing.as_ptr(),
            DACL_SECURITY_INFORMATION,
            descriptor,
            length,
            &mut length,
        )
    } == 0
        || unsafe { SetFileSecurityW(staged.as_ptr(), DACL_SECURITY_INFORMATION, descriptor) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
