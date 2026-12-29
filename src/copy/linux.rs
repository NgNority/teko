//! The clipboard of a Linux desktop. There, what was copied stays with the app
//! that copied it, which hands it out in whichever form is asked for. So it is
//! gone when the app closes, unless the desktop keeps a clipboard history.
//!
//! On Wayland this needs a compositor that lets apps set the clipboard without
//! a click in their window. Where it does not, as on GNOME, it goes by X11,
//! which the desktop passes on.

use std::path::PathBuf;

use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};

use super::Contents;
use crate::reveal::file_uri;

mod x11;

#[derive(Default)]
pub struct Clipboard {
    /// Started when first needed.
    x11: Option<x11::Owner>,
}

/// The forms of `contents`, each with its name: the files as a list of
/// addresses, as file managers want them, and one still picture as an image.
fn forms(contents: &Contents) -> Vec<(&'static str, Vec<u8>)> {
    let addresses: Vec<String> = contents
        .files
        .iter()
        .map(PathBuf::as_path)
        .map(file_uri)
        .collect();
    let list: String = addresses.iter().map(|uri| format!("{uri}\r\n")).collect();
    let gnome = format!("copy\n{}", addresses.join("\n"));
    let mut forms = vec![
        ("text/uri-list", list.into_bytes()),
        // For file managers that do not paste a plain list.
        ("x-special/gnome-copied-files", gnome.into_bytes()),
    ];
    if let Some(image) = &contents.image {
        forms.push(("image/png", image.png.clone()));
    }
    forms
}

impl super::Clipboard for Clipboard {
    fn put(&mut self, contents: &Contents) -> Result<(), String> {
        let forms = forms(contents);
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let sources = forms
                .iter()
                .map(|(name, data)| MimeSource {
                    source: Source::Bytes(data.clone().into_boxed_slice()),
                    mime_type: MimeType::Specific((*name).to_owned()),
                })
                .collect();
            if Options::new().copy_multi(sources).is_ok() {
                return Ok(());
            }
        }
        let owner = match &mut self.x11 {
            Some(owner) => owner,
            none => none.insert(x11::Owner::start()?),
        };
        owner.put(forms)
    }
}
