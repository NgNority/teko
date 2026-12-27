//! The window contents: a top bar, and the grid or one file shown large.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::bench::{Bench, Setup, Step};
use crate::cache::Cache;
use crate::folders::Folders;
use crate::grid::{CELL_SIZES, Grid};
use crate::indexer::Listing;
use crate::library::Library;
use crate::memory;
use crate::preview::{FPS, is_gif};
use crate::readout::Readout;
use crate::scan::Scan;
use crate::selection::Selection;
use crate::settings::{MOVING, Settings};
use crate::stats::{Clock, Timing};
use crate::thumbnails::{Picture, Thumbnails};
use crate::viewer::Viewer;

/// A sleep shorter than this is no longer than a frame of the screen.
const SHORT_SLEEP: Duration = Duration::from_millis(20);

/// The files in the grid: those of the library, or of the one folder the
/// benchmark was given.
enum Folder {
    /// The library has not been read yet.
    Opening,
    Scanning(Scan),
    Listed(Arc<[PathBuf]>, Box<Thumbnails>),
    Failed(String),
}

pub struct BooruManager {
    /// The benchmark's folder.
    path: Option<PathBuf>,
    folder: Folder,
    /// The library's folders. `None` in a benchmark.
    folders: Option<Folders>,
    grid: Grid,
    selection: Selection,
    /// The file shown large, in place of the grid.
    viewer: Option<Viewer>,
    clock: Clock,
    readout: Readout,
    bench: Option<Bench>,
    settings: Settings,
    /// Where the settings are kept. `None` if the system has no such folder.
    settings_file: Option<PathBuf>,
    /// GIFs moving in the last frame.
    moving: usize,
    /// How long the last frame asked to sleep until the next GIF frame.
    sleep: Option<Duration>,
    /// Whether the GIFs that should move on screen did in the last frame.
    settled: bool,
}

impl BooruManager {
    /// `paths` are folders to add to the library. With `bench` set, the app
    /// instead runs the scroll test on the first of them and then closes,
    /// without opening the library. `cell` is the size of the cells to start
    /// with.
    pub fn new(
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        bench: Option<PathBuf>,
        cell: Option<f32>,
    ) -> Self {
        let mut grid = Grid::default();
        if let Some(cell) = cell {
            grid.cell = cell;
        }
        let (mut path, mut folders) = (None, None);
        let folder = if bench.is_some() {
            path = paths.into_iter().next();
            let ctx = ctx.clone();
            Folder::Scanning(Scan::start(path.clone().unwrap_or_default(), move || {
                ctx.request_repaint()
            }))
        } else if let Some(file) = Library::default_file() {
            folders = Some(Folders::start(file, paths, ctx));
            Folder::Opening
        } else {
            Folder::Failed("the system has no folder for data".to_owned())
        };
        let settings_file = Settings::default_file();
        let settings = settings_file
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        Self {
            settings,
            settings_file,
            path,
            folder,
            folders,
            grid,
            selection: Selection::default(),
            viewer: None,
            moving: 0,
            sleep: None,
            settled: false,
            clock: Clock::default(),
            readout: Readout::default(),
            bench: bench.map(Bench::new),
        }
    }

    /// Puts the library's files in the grid. What is selected, open or loaded
    /// stays with its file.
    fn show_listing(
        &mut self,
        ctx: &egui::Context,
        before: Option<Arc<Listing>>,
        after: Arc<Listing>,
    ) {
        let files = Arc::clone(&after.files);
        let Folder::Listed(shown, thumbnails) = &mut self.folder else {
            let thumbnails = Thumbnails::start(
                Arc::clone(&files),
                Cache::default_folder(),
                self.settings.preview_fps,
                ctx.clone(),
            );
            self.folder = Folder::Listed(files, Box::new(thumbnails));
            return;
        };
        let before = before.unwrap_or_default();
        let places: HashMap<&Path, usize> = files
            .iter()
            .enumerate()
            .map(|(index, path)| (path.as_path(), index))
            .collect();
        let moved = |old: usize| places.get(before.files.get(old)?.as_path()).copied();
        // Not one whose contents changed.
        let kept = |old: usize| moved(old).filter(|&new| before.marks[old] == after.marks[new]);
        thumbnails.relist(
            Arc::clone(&files),
            Cache::default_folder(),
            kept,
            ctx.clone(),
        );
        self.selection.remap(moved);
        self.grid.relist(before.files.len(), moved);
        if let Some(viewer) = &mut self.viewer
            && !viewer.relist(Arc::clone(&files), moved, kept, ctx)
        {
            self.viewer = None;
            self.grid.restore(None);
        }
        *shown = Arc::clone(&files);
    }

    /// Puts a changed setting to use, and keeps it.
    fn apply_settings(&mut self) {
        if let Folder::Listed(_, thumbnails) = &mut self.folder {
            thumbnails.set_preview_fps(self.settings.preview_fps);
        }
        if let Some(file) = &self.settings_file
            && let Err(error) = self.settings.save(file)
        {
            eprintln!("could not save {}: {error}", file.display());
        }
    }

    /// Goes back to the grid. If the arrows moved to another file, that one
    /// is selected and scrolled to.
    fn close_viewer(&mut self, ctx: &egui::Context) {
        let Some(viewer) = self.viewer.take() else {
            return;
        };
        let reveal = viewer.moved().then_some(viewer.index());
        if let Some(index) = reveal {
            self.selection.only(index);
        }
        self.grid.restore(reveal);
        ctx.request_repaint();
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
                match bench.step(now, timing, textures, self.settled, files, extent) {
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
                            previews: thumbnails.previews(),
                            preview_fps: self.settings.preview_fps,
                            moving_gifs: self.settings.moving_gifs,
                            peak_memory: memory::process().map(|memory| memory.peak),
                        })
                    }
                }
            }
            Folder::Listed(..) => "The benchmark failed: no images in the folder.\n".to_owned(),
            Folder::Failed(error) => format!("The benchmark failed: {error}\n"),
            Folder::Opening => return,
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
            let waited = self.sleep.is_some_and(|sleep| {
                sleep > SHORT_SLEEP && timing.interval >= 0.9 * 1000.0 * sleep.as_secs_f32()
            });
            self.readout.record(timing, waited);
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
                        self.settings.preview_fps,
                        ui.ctx().clone(),
                    );
                    Folder::Listed(files, Box::new(thumbnails))
                }
                Err(error) => Folder::Failed(error.to_string()),
            };
        }

        if let Some(folders) = &mut self.folders {
            let changed = folders.update(ui.ctx());
            if let Some(error) = folders.failed() {
                self.folder = Folder::Failed(error.to_owned());
            } else if let Some((before, after)) = changed {
                self.show_listing(ui.ctx(), before, after);
            }
        }

        let textures = texture_bytes(ui.ctx());
        self.run_bench(ui.ctx(), frame, now, timing, textures);

        // A copy, so that the settings can change while it is in use.
        let path = self.path.clone().unwrap_or_default();
        let path = path.display();

        // Applied after the bar, which borrows what this needs.
        let mut chosen = false;
        let mut close = self
            .viewer
            .as_mut()
            .is_some_and(|viewer| viewer.keys(ui.ctx()));
        egui::Panel::top("bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(viewer) = &mut self.viewer {
                    close |= viewer.bar(ui);
                    return;
                }
                if let Some(folders) = &mut self.folders {
                    folders.menu(ui, frame);
                    ui.separator();
                }
                // The benchmark keeps the size it started with.
                let slider = egui::Slider::new(&mut self.grid.cell, CELL_SIZES).show_value(false);
                ui.add_enabled(self.bench.is_none(), slider);
                ui.label("Size");
                ui.separator();
                ui.label("GIF previews up to");
                let value = egui::DragValue::new(&mut self.settings.preview_fps)
                    .range(FPS)
                    .speed(0.2)
                    .suffix(" fps")
                    // Not while typing, or "30" would pass through 3.
                    .update_while_editing(false);
                let response = ui.add_enabled(self.bench.is_none(), value);
                // Once chosen, not at every step of a drag, because each new
                // value makes the previews again.
                chosen = response.drag_stopped() || (response.changed() && !response.dragged());
                ui.label("moving at once");
                let value = egui::DragValue::new(&mut self.settings.moving_gifs)
                    .range(MOVING)
                    .update_while_editing(false);
                let response = ui
                    .add_enabled(self.bench.is_none(), value)
                    .on_hover_text("The rest move when the pointer is over them.");
                chosen |= response.drag_stopped() || (response.changed() && !response.dragged());
                ui.separator();
                let status = match &self.folder {
                    Folder::Failed(_) => String::new(),
                    Folder::Opening => "Opening the library…".to_owned(),
                    Folder::Scanning(scan) => format!("Scanning… {} found", scan.found()),
                    Folder::Listed(files, thumbnails) => {
                        let files = match files.len() {
                            1 => "1 file".to_owned(),
                            count => format!("{count} files"),
                        };
                        let (progress, previews) = (thumbnails.progress(), thumbnails.previews());
                        let activity = self.folders.as_ref().and_then(Folders::activity);
                        if let Some(activity) = activity {
                            format!("{files}, {activity}")
                        } else if progress.ready() < progress.total {
                            format!(
                                "{files}, {} of {} thumbnails ready",
                                progress.ready(),
                                progress.total
                            )
                        } else if previews.ready() < previews.total {
                            format!(
                                "{files}, {} of {} GIF previews ready",
                                previews.ready(),
                                previews.total
                            )
                        } else {
                            files
                        }
                    }
                };
                ui.label(status);
                if self.selection.len() > 0 {
                    ui.label(format!("{} selected", self.selection.len()));
                }
                ui.add(egui::Label::new(path.to_string()).truncate());
            });
        });

        if let Some(folders) = &mut self.folders {
            folders.notices(ui);
        }

        if chosen {
            self.apply_settings();
        }
        if close {
            self.close_viewer(ui.ctx());
        }

        egui::Panel::bottom("readout").show(ui, |ui| {
            let text = self.readout.text(now, textures, self.moving);
            ui.add(egui::Label::new(egui::RichText::new(text).monospace()).truncate());
        });

        (self.moving, self.sleep, self.settled) = (0, None, false);
        egui::CentralPanel::default().show(ui, |ui| match &mut self.folder {
            Folder::Opening | Folder::Scanning(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Folder::Failed(error) if self.folders.is_some() => {
                message(ui, &format!("Could not open the library: {error}"));
            }
            Folder::Failed(error) => message(ui, &format!("Could not open {path}: {error}")),
            Folder::Listed(files, _) if files.is_empty() => match &mut self.folders {
                Some(folders) => folders.empty(ui, frame),
                None => message(ui, &format!("No JPEG, PNG, WebP or GIF files in {path}")),
            },
            Folder::Listed(_, thumbnails) if self.viewer.is_some() => {
                if let Some(viewer) = &mut self.viewer {
                    let placeholder = match thumbnails.picture(viewer.index()) {
                        Picture::Ready(shown) => Some(shown),
                        Picture::Loading | Picture::Broken => None,
                    };
                    viewer.show(ui, placeholder);
                    self.sleep = viewer.sleep;
                }
            }
            Folder::Listed(files, thumbnails) => {
                let shown = self.grid.show(ui, files, &mut self.selection, |index| {
                    thumbnails.picture(index)
                });
                // Not while the benchmark drives the grid.
                if let Some(index) = shown.open
                    && self.bench.is_none()
                {
                    self.viewer = Some(Viewer::open(Arc::clone(files), index, ui.ctx()));
                    ui.ctx().request_repaint();
                }
                let view = shown.view;
                if let Some(bench) = &mut self.bench {
                    let shown = view
                        .visible
                        .clone()
                        .filter(|&index| !matches!(thumbnails.picture(index), Picture::Loading))
                        .count();
                    bench.cells(shown, view.visible.len());
                }
                let most = usize::from(self.settings.moving_gifs);
                let tick = thumbnails.update(ui.ctx(), &view, files.len(), most);
                if let Some(bench) = &mut self.bench {
                    bench.gifs(tick.moving, tick.frames, tick.late);
                }
                (self.moving, self.sleep, self.settled) = (tick.moving, tick.wake, tick.settled);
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
