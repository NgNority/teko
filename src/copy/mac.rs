//! The pasteboard of a Mac. Each file is an item with its address. One still
//! picture has its image on the same item, so an app takes the one it can use,
//! and Finder and chat apps take the file.

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
    NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSURL};

use super::Contents;

/// The system keeps what is put there, also after the app closes.
#[derive(Default)]
pub struct Clipboard {
    /// A pasteboard of its own for tests, which leave the user's alone.
    #[cfg(test)]
    pub(super) named: Option<String>,
}

impl Clipboard {
    fn pasteboard(&self) -> Retained<NSPasteboard> {
        #[cfg(test)]
        if let Some(name) = &self.named {
            let name = objc2_foundation::NSString::from_str(name);
            return NSPasteboard::pasteboardWithName(&name);
        }
        NSPasteboard::generalPasteboard()
    }
}

impl super::Clipboard for Clipboard {
    fn put(&mut self, contents: &Contents) -> Result<(), String> {
        autoreleasepool(|_| {
            let mut items = Vec::with_capacity(contents.files.len());
            for file in &contents.files {
                let url = NSURL::from_file_path(file)
                    .and_then(|url| url.absoluteString())
                    .ok_or_else(|| format!("no address for {}", file.display()))?;
                let item = NSPasteboardItem::new();
                // SAFETY: AppKit's own names for types, which are never nil.
                let (file_url, png) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypePNG) };
                let mut set = item.setString_forType(&url, file_url);
                if let Some(image) = &contents.image {
                    set &= item.setData_forType(&NSData::with_bytes(&image.png), png);
                }
                if !set {
                    return Err("the pasteboard did not take it".to_owned());
                }
                items.push(ProtocolObject::<dyn NSPasteboardWriting>::from_retained(
                    item,
                ));
            }
            let pasteboard = self.pasteboard();
            pasteboard.clearContents();
            if pasteboard.writeObjects(&NSArray::from_retained_slice(&items)) {
                Ok(())
            } else {
                Err("the pasteboard did not take it".to_owned())
            }
        })
    }
}
