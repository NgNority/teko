//! How much room is left on a disk.

use std::io;
use std::path::Path;

/// The bytes this user may still write on the disk that holds `folder`.
#[cfg(unix)]
pub fn free(folder: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;

    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: the struct is plain integers, so all zeros is a valid value.
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: the path ends with a zero and the buffer is of the right type.
    if unsafe { libc::statvfs(folder.as_ptr(), &raw mut info) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // Their types differ from one system to another.
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    Ok((info.f_bavail as u64).saturating_mul(info.f_frsize as u64))
}

/// The bytes this user may still write on the disk that holds `folder`.
#[cfg(windows)]
pub fn free(folder: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path ends with a zero, and the sizes not asked for may be null.
    let done = unsafe {
        GetDiskFreeSpaceExW(
            folder.as_ptr(),
            &raw mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}
