//! Tells whether a folder is on a network drive.

use std::fs;
use std::path::Path;

pub fn is_remote(folder: &Path) -> bool {
    // A link or a junction may lead to another drive than it is on.
    on_network(&fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned()))
}

/// Whether `folder` is named by a server, or is on a mapped drive.
#[cfg(windows)]
fn on_network(folder: &Path) -> bool {
    use std::path::{Component, Prefix};

    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;

    let Some(Component::Prefix(prefix)) = folder.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: `root` is a string that ends in a nought.
            unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
        }
        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn on_network(folder: &Path) -> bool {
    statfs(folder).is_some_and(|drive| drive.f_flags & libc::MNT_LOCAL as u32 == 0)
}

#[cfg(target_os = "linux")]
fn on_network(folder: &Path) -> bool {
    // The kinds of file system that another computer can change unheard. FUSE
    // is how sshfs, rclone and the desktop's shares are mounted, and some local
    // drives too, which only get looked at more than they need.
    const REMOTE: [u32; 10] = [
        0x6969,      // NFS
        0x517b,      // SMB
        0xff53_4d42, // CIFS
        0xfe53_4d42, // SMB 2
        0x6573_5546, // FUSE
        0x0102_1997, // 9P, as in virtual machines and WSL
        0x00c3_6400, // Ceph
        0x5346_414f, // AFS
        0x7375_7245, // Coda
        0x786f_4256, // VirtualBox shared folders
    ];
    statfs(folder).is_some_and(|drive| REMOTE.contains(&(drive.f_type as u32)))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn on_network(_: &Path) -> bool {
    false
}

/// What the system knows of the drive `folder` is on.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn statfs(folder: &Path) -> Option<libc::statfs> {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;

    let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut drive = MaybeUninit::uninit();
    // SAFETY: `folder` ends in a nought, and `drive` has room for the answer.
    let answered = unsafe { libc::statfs(folder.as_ptr(), drive.as_mut_ptr()) } == 0;
    // SAFETY: filled in if the call succeeded.
    answered.then(|| unsafe { drive.assume_init() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn a_folder_on_this_computer_is_not_remote() {
        let dir = TempDir::new("network-local");
        assert!(!is_remote(dir.path()));
        assert!(!is_remote(&dir.path().join("not-there")));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_that_names_a_server_is_remote() {
        assert!(is_remote(Path::new(r"\\no-such-server\share\pictures")));
    }
}
