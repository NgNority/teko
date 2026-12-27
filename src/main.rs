// Stops Windows from opening a console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod grid;
mod scan;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    let folder = std::env::args_os().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };

    eframe::run_native(
        "booru-manager",
        options,
        Box::new(|cc| Ok(Box::new(app::BooruManager::new(&cc.egui_ctx, folder)))),
    )
}
