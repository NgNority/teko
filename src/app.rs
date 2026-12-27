//! The window contents: a top bar and the grid.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::grid::{CELL_SIZES, Grid};
use crate::scan::Scan;

enum Folder {
    /// The app was started without one.
    None,
    Scanning(Scan),
    Listed(Vec<PathBuf>),
    Failed(String),
}

pub struct BooruManager {
    path: Option<PathBuf>,
    folder: Folder,
    grid: Grid,
}

impl BooruManager {
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>) -> Self {
        let folder = match &path {
            Some(path) => {
                let ctx = ctx.clone();
                Folder::Scanning(Scan::start(path.clone(), move || ctx.request_repaint()))
            }
            None => Folder::None,
        };
        Self {
            path,
            folder,
            grid: Grid::default(),
        }
    }
}

impl eframe::App for BooruManager {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Folder::Scanning(scan) = &self.folder
            && let Some(result) = scan.poll()
        {
            self.folder = match result {
                Ok(files) => Folder::Listed(files),
                Err(error) => Folder::Failed(error.to_string()),
            };
        }

        let path = self.path.as_deref().unwrap_or(Path::new("")).display();

        egui::Panel::top("bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.grid.cell, CELL_SIZES).show_value(false));
                ui.label("Size");
                ui.separator();
                let status = match &self.folder {
                    Folder::None | Folder::Failed(_) => String::new(),
                    Folder::Scanning(scan) => format!("Scanning… {} found", scan.found()),
                    Folder::Listed(files) if files.len() == 1 => "1 file".to_owned(),
                    Folder::Listed(files) => format!("{} files", files.len()),
                };
                ui.label(status);
                ui.add(egui::Label::new(path.to_string()).truncate());
            });
        });

        egui::CentralPanel::default().show(ui, |ui| match &self.folder {
            Folder::None => message(ui, "Start the app with a folder: booru-manager <folder>"),
            Folder::Scanning(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Folder::Failed(error) => message(ui, &format!("Could not open {path}: {error}")),
            Folder::Listed(files) if files.is_empty() => {
                message(ui, &format!("No JPEG, PNG, WebP or GIF files in {path}"));
            }
            Folder::Listed(files) => self.grid.show(ui, files),
        });
    }
}

fn message(ui: &mut egui::Ui, text: &str) {
    ui.centered_and_justified(|ui| ui.label(text));
}
