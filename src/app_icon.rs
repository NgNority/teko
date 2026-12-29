//! The app's icon on its window, the taskbar and the Dock. The drawings, and
//! everything made from them, are in `assets/icon`.

use eframe::egui::{IconData, ViewportBuilder};

/// Gives the window its icon. Without this, eframe shows its own. On Windows,
/// eframe shrinks it to the sizes of the title bar and the taskbar, and the
/// program file has an icon of its own, put there by `build.rs`.
pub fn on(viewport: ViewportBuilder) -> ViewportBuilder {
    viewport.with_icon(icon())
}

fn icon() -> IconData {
    // A Mac's Dock leaves more room around an icon than other desktops do.
    #[cfg(target_os = "macos")]
    let png: &[u8] = include_bytes!("../assets/icon/dock.png");
    #[cfg(not(target_os = "macos"))]
    let png: &[u8] = include_bytes!("../assets/icon/linux/256.png");
    // A test decodes both, so this does not fail in a build.
    eframe::icon_data::from_png_bytes(png).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icons_can_be_read() {
        for (png, size) in [
            (&include_bytes!("../assets/icon/dock.png")[..], 512),
            (&include_bytes!("../assets/icon/linux/256.png")[..], 256),
        ] {
            let icon = eframe::icon_data::from_png_bytes(png).unwrap();
            assert_eq!((icon.width, icon.height), (size, size));
        }
    }
}
