//! The window contents: a top bar and the grid.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;

use crate::bench::{Bench, Setup, Step, is_gif};
use crate::cache::Cache;
use crate::grid::{CELL_SIZES, Grid};
use crate::memory;
use crate::readout::Readout;
use crate::scan::Scan;
use crate::stats::{Clock, Timing};
use crate::thumbnails::{Picture, Thumbnails};

enum Folder {
    /// The app was started without one.
    None,
    Scanning(Scan),
    Listed(Arc<[PathBuf]>, Thumbnails),
    Failed(String),
}

pub struct BooruManager {
    path: Option<PathBuf>,
    folder: Folder,
    grid: Grid,
    clock: Clock,
    readout: Readout,
    bench: Option<Bench>,
}

impl BooruManager {
    /// With `bench` set, the app runs the scroll test and then closes.
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>, bench: Option<PathBuf>) -> Self {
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
            clock: Clock::default(),
            readout: Readout::default(),
            bench: bench.map(Bench::new),
        }
    }

    /// Moves the benchmark along by one frame, and closes the window when it
    /// is over.
    fn run_bench(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        now: Instant,
        timing: Option<Timing>,
        textures: u64,
    ) {
        let Some(bench) = &mut self.bench else { return };
        // Draw frames without waiting for input.
        ctx.request_repaint();
        let text = match &self.folder {
            Folder::Scanning(_) => return,
            Folder::Listed(files, thumbnails) if !files.is_empty() => {
                let Some(extent) = self.grid.extent() else {
                    return;
                };
                match bench.step(now, timing, textures, files, extent) {
                    Step::ScrollTo(offset) => {
                        self.grid.drive_to(offset);
                        return;
                    }
                    Step::Done => {
                        let window = ctx.content_rect().size();
                        bench.summary(&Setup {
                            folder: self.path.clone().unwrap_or_default(),
                            files: files.len(),
                            gifs: files.iter().filter(|path| is_gif(path)).count(),
                            window: [window.x, window.y],
                            scale: ctx.pixels_per_point(),
                            cell: self.grid.cell,
                            graphics: graphics(frame),
                            thumbnails: thumbnails.progress(),
                            peak_memory: memory::process().map(|memory| memory.peak),
                        })
                    }
                }
            }
            Folder::Listed(..) => "The benchmark failed: no images in the folder.\n".to_owned(),
            Folder::Failed(error) => format!("The benchmark failed: {error}\n"),
            Folder::None => "The benchmark failed: no folder was given.\n".to_owned(),
        };
        println!("{text}");
        if let Err(error) = std::fs::write(&bench.output, text) {
            eprintln!("could not write {}: {error}", bench.output.display());
        }
        self.bench = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for BooruManager {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let timing = self
            .clock
            .tick(ui.ctx().cumulative_frame_nr(), now, frame.info().cpu_usage);
        if let Some(timing) = timing {
            self.readout.record(timing);
        }

        if let Folder::Scanning(scan) = &self.folder
            && let Some(result) = scan.poll()
        {
            self.folder = match result {
                Ok(files) => {
                    let files: Arc<[PathBuf]> = files.into();
                    let thumbnails = Thumbnails::start(
                        Arc::clone(&files),
                        Cache::default_folder(),
                        ui.ctx().clone(),
                    );
                    Folder::Listed(files, thumbnails)
                }
                Err(error) => Folder::Failed(error.to_string()),
            };
        }

        let textures = texture_bytes(ui.ctx());
        self.run_bench(ui.ctx(), frame, now, timing, textures);

        let path = self.path.as_deref().unwrap_or(Path::new("")).display();

        egui::Panel::top("bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                // The benchmark keeps the size it started with.
                let slider = egui::Slider::new(&mut self.grid.cell, CELL_SIZES).show_value(false);
                ui.add_enabled(self.bench.is_none(), slider);
                ui.label("Size");
                ui.separator();
                let status = match &self.folder {
                    Folder::None | Folder::Failed(_) => String::new(),
                    Folder::Scanning(scan) => format!("Scanning… {} found", scan.found()),
                    Folder::Listed(files, thumbnails) => {
                        let files = match files.len() {
                            1 => "1 file".to_owned(),
                            count => format!("{count} files"),
                        };
                        let progress = thumbnails.progress();
                        if progress.ready() < progress.total {
                            format!(
                                "{files}, {} of {} thumbnails ready",
                                progress.ready(),
                                progress.total
                            )
                        } else {
                            files
                        }
                    }
                };
                ui.label(status);
                ui.add(egui::Label::new(path.to_string()).truncate());
            });
        });

        egui::Panel::bottom("readout").show(ui, |ui| {
            let text = self.readout.text(now, textures);
            ui.add(egui::Label::new(egui::RichText::new(text).monospace()).truncate());
        });

        egui::CentralPanel::default().show(ui, |ui| match &mut self.folder {
            Folder::None => message(ui, "Start the app with a folder: booru-manager <folder>"),
            Folder::Scanning(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Folder::Failed(error) => message(ui, &format!("Could not open {path}: {error}")),
            Folder::Listed(files, _) if files.is_empty() => {
                message(ui, &format!("No JPEG, PNG, WebP or GIF files in {path}"));
            }
            Folder::Listed(files, thumbnails) => {
                let view = self.grid.show(ui, files, |index| thumbnails.picture(index));
                if let Some(bench) = &mut self.bench {
                    let shown = view
                        .visible
                        .clone()
                        .filter(|&index| !matches!(thumbnails.picture(index), Picture::Loading))
                        .count();
                    bench.cells(shown, view.visible.len());
                }
                thumbnails.update(ui.ctx(), &view, files.len());
            }
        });
    }
}

fn message(ui: &mut egui::Ui, text: &str) {
    ui.centered_and_justified(|ui| ui.label(text));
}

/// Bytes of the textures the app has allocated. All of them are made through
/// egui for now, so any made directly with wgpu must be added here.
fn texture_bytes(ctx: &egui::Context) -> u64 {
    let textures = ctx.tex_manager();
    let textures = textures.read();
    textures
        .allocated()
        .map(|(_, texture)| texture.bytes_used() as u64)
        .sum()
}

/// The graphics card or software renderer in use.
fn graphics(frame: &eframe::Frame) -> String {
    frame.wgpu_render_state().map_or_else(
        || "unknown".to_owned(),
        |state| {
            let info = state.adapter.get_info();
            format!("{} ({:?}, {:?})", info.name, info.device_type, info.backend)
        },
    )
}
