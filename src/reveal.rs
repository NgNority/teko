//! Showing a file in the system's file manager: Finder, File Explorer, or the
//! desktop's own on Linux. It opens the folder with the file selected, and on
//! Linux only the folder if the file manager cannot select. All of it happens
//! on a thread of its own, so the window does not wait for the other app.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use eframe::egui;

use crate::priority;

/// What the button for it says.
pub const LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in File Explorer"
} else {
    "Show in folder"
};

pub struct Reveal {
    sender: Sender<String>,
    problems: Receiver<String>,
}

impl Default for Reveal {
    fn default() -> Self {
        let (sender, problems) = mpsc::channel();
        Self { sender, problems }
    }
}

impl Reveal {
    /// Shows `file` in the file manager. What goes wrong comes out of
    /// `problems` later.
    pub fn show(&self, file: PathBuf, ctx: &egui::Context) {
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            priority::user_is_waiting();
            if let Err(problem) = reveal(&file) {
                // Nobody is listening if the window has closed.
                let _ = sender.send(problem);
                ctx.request_repaint();
            }
        });
    }

    /// What could not be shown since the last call, to tell the user.
    pub fn problems(&self) -> impl Iterator<Item = String> + '_ {
        self.problems.try_iter()
    }
}

/// An error says why first, as a long path may be cut off.
fn reveal(file: &Path) -> Result<(), String> {
    // Looked at here, because a file manager opens some other folder for a
    // file that is not there, or says nothing. A drive on the network can take
    // long to answer.
    match file.try_exists() {
        Ok(true) => select(file)
            .map_err(|error| format!("Could not show the file ({error}): {}", file.display())),
        Ok(false) => Err(format!("The file is no longer there: {}", file.display())),
        Err(error) => Err(format!(
            "Could not look for the file ({error}): {}",
            file.display()
        )),
    }
}

#[cfg(target_os = "macos")]
fn select(file: &Path) -> Result<(), String> {
    // The path is an argument of its own, so nothing in it needs quoting.
    let output = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(file)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said.trim().to_owned())
}

#[cfg(windows)]
fn select(file: &Path) -> Result<(), String> {
    // Not `explorer /select,`, which reads its command line in a way of its
    // own that commas and quotes can upset.
    windows::select(file)
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{ILFree, SHOpenFolderAndSelectItems, SHParseDisplayName};

    /// COM, for as long as this lives, on the thread that made it.
    pub(super) struct Com;

    impl Com {
        pub(super) fn start() -> Result<Self, String> {
            let kind = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
            // SAFETY: the pointer is reserved and must be null.
            let result = unsafe { CoInitializeEx(ptr::null(), kind) };
            check(result).map(|()| Self)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: balances the call in `start`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }

    /// The shell's own name for a file.
    pub(super) struct Item(*mut ITEMIDLIST);

    impl Item {
        pub(super) fn new(file: &Path) -> Result<Self, String> {
            // The shell does not take `/` between the parts.
            let file: std::path::PathBuf = file.components().collect();
            let mut wide: Vec<u16> = file.as_os_str().encode_wide().collect();
            wide.push(0);
            let mut item = ptr::null_mut();
            // SAFETY: `wide` ends in a zero and outlives the call, and `item`
            // is where the call puts what it allocates.
            let result = unsafe {
                SHParseDisplayName(
                    wide.as_ptr(),
                    ptr::null_mut(),
                    &mut item,
                    0,
                    ptr::null_mut(),
                )
            };
            check(result)?;
            Ok(Self(item))
        }
    }

    impl Drop for Item {
        fn drop(&mut self) {
            // SAFETY: allocated by `SHParseDisplayName` and freed once.
            unsafe { ILFree(self.0) };
        }
    }

    fn check(result: i32) -> Result<(), String> {
        if result >= 0 {
            return Ok(());
        }
        Err(std::io::Error::from_raw_os_error(result).to_string())
    }

    pub(super) fn select(file: &Path) -> Result<(), String> {
        let _com = Com::start()?;
        let item = Item::new(file)?;
        // SAFETY: `item` is a whole item list. With no others given, its folder
        // is opened and it is selected there.
        check(unsafe { SHOpenFolderAndSelectItems(item.0, 0, ptr::null(), 0) })
    }
}

/// The file managers of Linux desktops take requests over D-Bus. Where none
/// does, the folder is opened with nothing selected.
#[cfg(all(unix, not(target_os = "macos")))]
fn select(file: &Path) -> Result<(), String> {
    show_item(file).or_else(|_| {
        let folder = file.parent().unwrap_or(file);
        open_folder(folder)
    })
}

/// Asks the file manager to open the folder and select the file.
#[cfg(all(unix, not(target_os = "macos")))]
fn show_item(file: &Path) -> zbus::Result<()> {
    let bus = zbus::blocking::connection::Builder::session()?
        // It may have to be started first.
        .method_timeout(std::time::Duration::from_secs(20))
        .build()?;
    let name = "org.freedesktop.FileManager1";
    // The second is for the window to take the focus, from a launcher that
    // gave an id for that. There is none.
    let arguments = (vec![file_uri(file)], "");
    bus.call_method(
        Some(name),
        "/org/freedesktop/FileManager1",
        Some(name),
        "ShowItems",
        &arguments,
    )?;
    Ok(())
}

/// The `file://` address of an absolute path, whatever bytes are in its name.
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn file_uri(file: &Path) -> String {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;

    let mut uri = "file://".to_owned();
    for &byte in file.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            // Writing to a string cannot fail.
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_folder(folder: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};

    // It may not return before the file manager is closed, which only this
    // thread waits for.
    let status = Command::new("xdg-open")
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map_err(|error| format!("xdg-open: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdg-open: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;
    use crate::testing::TempDir;

    /// Names that a command line or an address could take apart.
    const AWKWARD: &str = "a b, 'c' #1 100% & é 絵.png";

    #[test]
    fn a_file_that_is_gone_is_said_and_nothing_is_opened() {
        let dir = TempDir::new("reveal-gone");
        let file = dir.path().join(AWKWARD);
        let ctx = egui::Context::default();
        let reveal = Reveal::default();
        reveal.show(file.clone(), &ctx);
        let problem = reveal.problems.recv_timeout(Duration::from_secs(10));
        assert_eq!(
            problem.unwrap(),
            format!("The file is no longer there: {}", file.display())
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn an_address_keeps_every_character_of_a_name() {
        let file = Path::new("/home/a b/x,\"y'#?%é.png");
        assert_eq!(
            file_uri(file),
            "file:///home/a%20b/x%2C%22y%27%23%3F%25%C3%A9.png"
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_shell_finds_files_with_awkward_names() {
        let dir = TempDir::new("reveal-names");
        let _com = windows::Com::start().unwrap();
        for name in [AWKWARD, "x,y.png", "it's (1); ^ = !.png"] {
            let folder = dir.path().join(name);
            fs::create_dir(&folder).unwrap();
            let file = folder.join(name);
            fs::write(&file, b"").unwrap();
            assert!(windows::Item::new(&file).is_ok(), "{}", file.display());
        }
        let missing = dir.path().join("missing.png");
        assert!(windows::Item::new(&missing).is_err());
    }

    /// Opens a real window, so it is run by hand: `cargo test
    /// shows_an_awkward_name -- --ignored`, then look that the file is the one
    /// selected.
    #[test]
    #[ignore = "opens a window of the file manager"]
    fn shows_an_awkward_name_in_the_file_manager() {
        // Windows does not allow `"` in names.
        let name = if cfg!(windows) {
            "a b, 'c' é 絵"
        } else {
            "a b, 'c' \"d\" é 絵"
        };
        // Left behind, as the window shows it.
        let folder = std::env::temp_dir().join(format!("booru-manager reveal {name}"));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{name}.png"));
        fs::write(folder.join("another.png"), b"").unwrap();
        fs::write(&file, b"").unwrap();
        reveal(&file).unwrap();
    }
}
