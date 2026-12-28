//! Adding a tagger of the user's own: the system's dialog for its model, then a
//! window that asks for what could not be told from the files and shows what
//! the tagger says of a picture, before it can be chosen.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use eframe::egui::{
    self, Button, ColorImage, ComboBox, DragValue, Label, RichText, TextEdit, TextureHandle,
    TextureOptions, Ui, UiBuilder, pos2, vec2,
};

use super::recognise::{Ask, Found, file_name, recognise, written};
use super::store::OwnStore;
use super::trial::{Run, Tried, try_tagger};
use crate::dialog::{self, Dialog, heading};
use crate::suggest::colour;
use crate::tagging::rating_name;

const SIZE: egui::Vec2 = vec2(640.0, 660.0);
/// The space around what the window shows, and the height of its buttons' row.
const MARGIN: f32 = 18.0;
const FOOTER: f32 = 50.0;
/// The picture is shown within a square of this size.
const PICTURE: f32 = 220.0;

/// The kinds of picture that the app reads.
const PICTURES: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];
/// The answers to what is put around a picture that is not square.
const AROUND: [(&str, Option<u8>); 4] = [
    ("White", Some(255)),
    ("Black", Some(0)),
    ("Grey", Some(128)),
    ("Nothing: it is stretched", None),
];

/// What the system's dialog has been opened for.
enum Picked {
    Model(Result<Box<Found>, String>),
    Tags(PathBuf),
    Picture(PathBuf),
}

/// Which of those is wanted.
#[derive(Clone, Copy)]
enum Pick {
    Model,
    Tags,
    Picture,
}

/// The settings and the picture that a trial was of.
type Trial = (BTreeMap<String, String>, PathBuf);

/// A tagger that is being added.
struct Open {
    model: PathBuf,
    ask: Ask,
    guess_sigmoid: bool,
    /// Its settings, but for the name.
    settings: BTreeMap<String, String>,
    name: String,
    picture: Option<PathBuf>,
    running: Option<(Trial, Receiver<Result<Tried, String>>)>,
    tried: Option<(Trial, Result<Tried, String>)>,
    /// The picture of the last trial, once it has been uploaded.
    shown: Option<TextureHandle>,
}

impl Open {
    fn new(found: Found, picture: Option<PathBuf>) -> Self {
        let mut settings = found.settings;
        let name = settings.remove("name").unwrap_or_default();
        Self {
            model: found.model,
            ask: found.ask,
            guess_sigmoid: found.guess_sigmoid,
            settings,
            name,
            picture,
            running: None,
            tried: None,
            shown: None,
        }
    }

    /// What a trial would now be of, if it can be run.
    fn wanted(&self) -> Option<Trial> {
        let picture = self.picture.clone()?;
        self.settings
            .contains_key("tags")
            .then(|| (self.settings.clone(), picture))
    }

    /// The trial of the answers as they are now.
    fn current(&self) -> Option<&Result<Tried, String>> {
        let wanted = self.wanted()?;
        let (of, result) = self.tried.as_ref()?;
        (*of == wanted).then_some(result)
    }

    /// Takes in a trial that has ended, and starts one if the answers have not
    /// been tried. One at a time: each holds the graphics card.
    fn keep_trying(&mut self, ctx: &egui::Context, store: &OwnStore, run: &Run) {
        if let Some((of, receiver)) = &self.running {
            let result = match receiver.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the trial stopped".to_owned()),
            };
            self.shown = None;
            self.tried = Some((of.clone(), result));
            self.running = None;
        }
        let Some(wanted) = self.wanted() else {
            return;
        };
        if self.tried.as_ref().is_some_and(|(of, _)| *of == wanted) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (mut settings, picture) = wanted.clone();
        // It has to have one, and the one being typed changes nothing it says.
        settings.insert("name".to_owned(), "Being tried".to_owned());
        let (store, run, ctx) = (store.clone(), run.clone(), ctx.clone());
        let guess = self.guess_sigmoid;
        thread::spawn(move || {
            let result = try_tagger(&store, &settings, guess, &picture, &run);
            // Nobody is listening if the window has closed.
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.running = Some((wanted, receiver));
    }

    /// The settings to keep it by.
    fn described(&self) -> BTreeMap<String, String> {
        let mut settings = self.settings.clone();
        if let Some(Ok(tried)) = self.current()
            && tried.sigmoid_found
        {
            settings.insert("sigmoid".to_owned(), "yes".to_owned());
        }
        settings.insert("name".to_owned(), self.name.trim().to_owned());
        settings
    }
}

/// The window's end of adding a tagger.
pub struct Adding {
    run: Run,
    picking: Option<Receiver<Option<Picked>>>,
    open: Option<Open>,
    /// Why the last file picked cannot be a tagger.
    refused: Option<String>,
    /// The picture that was selected when "Choose files…" was pressed.
    selected: Option<PathBuf>,
}

impl Adding {
    pub fn new(run: Run) -> Self {
        Self {
            run,
            picking: None,
            open: None,
            refused: None,
            selected: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Whether a dialog of the system's is open.
    pub fn choosing(&self) -> bool {
        self.picking.is_some()
    }

    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// Asks for the model of a tagger, to be tried on `selected`.
    pub fn choose(
        &mut self,
        selected: Option<PathBuf>,
        frame: &eframe::Frame,
        ctx: &egui::Context,
    ) {
        if self.picking.is_none() {
            self.refused = None;
            self.selected = selected;
            self.pick(Pick::Model, frame, ctx);
        }
    }

    /// Says why a tagger could not be added.
    pub fn refuse(&mut self, why: String) {
        self.refused = Some(why);
    }

    /// Stops saying why the last file was refused.
    pub fn forget_refused(&mut self) {
        self.refused = None;
    }

    /// The user picked the model at `path`.
    #[cfg(test)]
    pub fn picked_model(&mut self, path: &Path) {
        self.take(Picked::Model(recognise(path).map(Box::new)));
    }

    fn take(&mut self, picked: Picked) {
        match picked {
            Picked::Model(Ok(found)) => {
                self.open = Some(Open::new(*found, self.selected.clone()));
            }
            Picked::Model(Err(why)) => self.refused = Some(why),
            Picked::Tags(path) => {
                if let Some(open) = &mut self.open
                    && let Ok(path) = written(&path)
                {
                    open.settings.insert("tags".to_owned(), path);
                }
            }
            Picked::Picture(path) => {
                if let Some(open) = &mut self.open {
                    open.picture = Some(path);
                }
            }
        }
    }

    /// Opens the system's dialog for a file, without stopping the window.
    fn pick(&mut self, pick: Pick, frame: &eframe::Frame, ctx: &egui::Context) {
        // Made here, because macOS only allows it on the main thread, and
        // waited for on another.
        let dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        let dialog = match pick {
            Pick::Model => dialog
                .set_title("The tagger's model")
                .add_filter("ONNX model", &["onnx"]),
            Pick::Tags => dialog
                .set_title("The list of tags")
                .add_filter("List of tags", &["csv", "txt"]),
            Pick::Picture => dialog
                .set_title("A picture to try it on")
                .add_filter("Pictures", &PICTURES),
        };
        let chosen = dialog.pick_file();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let path = pollster::block_on(chosen).map(|file| file.path().to_owned());
            let picked = path.map(|path| match pick {
                // Read here, as it may be on a slow drive.
                Pick::Model => Picked::Model(recognise(&path).map(Box::new)),
                Pick::Tags => Picked::Tags(path),
                Pick::Picture => Picked::Picture(path),
            });
            let _ = sender.send(picked);
            ctx.request_repaint();
        });
        self.picking = Some(receiver);
    }

    /// Takes in what a dialog has returned.
    pub fn update(&mut self) {
        let Some(receiver) = &self.picking else {
            return;
        };
        let picked = match receiver.try_recv() {
            Ok(picked) => picked,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        self.picking = None;
        if let Some(picked) = picked {
            self.take(picked);
        }
    }

    /// Draws the window while a tagger is being added. Returns the settings of
    /// one that is to be added. No key is left for anything behind it.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        store: &OwnStore,
    ) -> Option<BTreeMap<String, String>> {
        let (mut pick, choosing) = (None, self.choosing());
        let added = self.window(ctx, store, choosing, &mut pick);
        if let Some(pick) = pick {
            self.pick(pick, frame, ctx);
        }
        added
    }

    /// [`Self::show`] but for opening the system's dialogs.
    fn window(
        &mut self,
        ctx: &egui::Context,
        store: &OwnStore,
        choosing: bool,
        pick: &mut Option<Pick>,
    ) -> Option<BTreeMap<String, String>> {
        let open = self.open.as_mut()?;
        open.keep_trying(ctx, store, &self.run);
        let (mut used, mut cancelled) = (false, false);
        let window = Dialog {
            id: "own tagger",
            title: "Your own tagger",
            close: "Close without adding (Esc)",
            size: SIZE,
        };
        let close = window.show(
            ctx,
            |_| {},
            |ui, body| {
                let split = body.bottom() - FOOTER;
                let top = egui::Rect::from_min_max(body.min, pos2(body.right(), split));
                ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
                    // A bar that stays, so that nothing below is missed.
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            let margin = egui::Margin::symmetric(MARGIN as i8, 12);
                            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                questions(ui, open, choosing, pick);
                                ui.separator();
                                trial(ui, open, choosing, pick);
                            });
                        });
                });
                let line = ui.visuals().widgets.noninteractive.bg_stroke;
                ui.painter().hline(body.x_range(), split, line);
                let footer = egui::Rect::from_min_max(pos2(body.left(), split), body.max)
                    .shrink2(vec2(MARGIN, 11.0));
                ui.scope_builder(UiBuilder::new().max_rect(footer), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let able = matches!(open.current(), Some(Ok(_)));
                        let button = Button::new("Use this tagger")
                            .selected(able)
                            .min_size(vec2(130.0, 28.0));
                        used = ui.add_enabled(able, button).clicked();
                        let button = Button::new("Cancel").min_size(vec2(90.0, 28.0));
                        cancelled = ui.add(button).clicked();
                    });
                });
            },
        );
        dialog::swallow_keys(ctx);
        let added = used.then(|| open.described());
        if used || cancelled || close {
            self.open = None;
            ctx.request_repaint();
        }
        added
    }
}

/// A line that names what is under it.
fn label(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    let strong = ui.visuals().strong_text_color();
    ui.label(RichText::new(text).color(strong));
}

fn small(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(12.0)).wrap());
}

/// The file, its name, and what could not be told from the files.
fn questions(ui: &mut Ui, open: &mut Open, choosing: bool, pick: &mut Option<Pick>) {
    let strong = ui.visuals().strong_text_color();
    let file = RichText::new(file_name(&open.model)).color(strong);
    ui.add(Label::new(file).wrap());
    if let Some(folder) = open.model.parent() {
        small(
            ui,
            &format!("In {}. It is used where it is.", folder.display()),
        );
    }
    label(ui, "Name");
    let name = TextEdit::singleline(&mut open.name).desired_width(260.0);
    ui.add(name).widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Name of the tagger")
    });

    if let Some(lists) = open.ask.tags.clone() {
        label(ui, "Which file lists the tags?");
        ui.horizontal(|ui| {
            let chosen = open
                .settings
                .get("tags")
                .map(|path| Path::new(path.as_str()));
            let shown = chosen.map_or_else(|| "None yet".to_owned(), file_name);
            let mut picked = None;
            ComboBox::from_id_salt("tags")
                .width(260.0)
                .truncate()
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for list in &lists {
                        let is = chosen == Some(list.as_path());
                        if ui.selectable_label(is, file_name(list)).clicked() {
                            picked = Some(list);
                        }
                    }
                });
            if let Some(path) = picked.and_then(|list| written(list).ok()) {
                open.settings.insert("tags".to_owned(), path);
            }
            if ui.add_enabled(!choosing, Button::new("Choose…")).clicked() {
                *pick = Some(Pick::Tags);
            }
        });
    }
    if open.ask.colors {
        label(ui, "Order of the colours");
        ui.horizontal(|ui| {
            let colors = open.settings.entry("colors".to_owned()).or_default();
            for (value, name) in [("rgb", "Red, green, blue"), ("bgr", "Blue, green, red")] {
                if ui.radio(colors == value, name).clicked() {
                    value.clone_into(colors);
                }
            }
        });
    }
    if open.ask.padding {
        label(ui, "What goes around a picture that is not square?");
        let settings = &open.settings;
        let pad = (settings.get("fit").map(String::as_str) != Some("stretch"))
            .then(|| settings.get("pad").and_then(|pad| pad.split(' ').next()))
            .flatten()
            .and_then(|first| first.parse::<u8>().ok());
        let shown = AROUND
            .iter()
            .find(|(_, value)| *value == pad)
            .map_or("Another colour", |(name, _)| name);
        let mut picked = None;
        ComboBox::from_id_salt("around")
            .width(260.0)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (name, value) in AROUND {
                    if ui.selectable_label(value == pad, name).clicked() {
                        picked = Some(value);
                    }
                }
            });
        if let Some(value) = picked {
            match value {
                Some(grey) => {
                    open.settings.insert("fit".to_owned(), "pad".to_owned());
                    let colour = format!("{grey} {grey} {grey}");
                    open.settings.insert("pad".to_owned(), colour);
                }
                None => {
                    open.settings.insert("fit".to_owned(), "stretch".to_owned());
                    open.settings.remove("pad");
                }
            }
        }
    }
    if open.ask.size {
        label(ui, "What size of picture does it take?");
        let value = open.settings.entry("size".to_owned()).or_default();
        let before: u32 = value.parse().unwrap_or(448);
        let mut side = before;
        // Once chosen, not at every step of a drag, as each is tried.
        let drag = DragValue::new(&mut side)
            .range(1..=4096)
            .suffix(" pixels")
            .update_while_editing(false);
        ui.add(drag);
        if side != before {
            *value = side.to_string();
        }
    }
    ui.add_space(4.0);
}

/// What the tagger says of a picture.
fn trial(ui: &mut Ui, open: &mut Open, choosing: bool, pick: &mut Option<Pick>) {
    heading(ui, "Try it");
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let another = match &open.picture {
            Some(picture) => {
                ui.label(format!("On {}", file_name(picture)));
                "Another picture…"
            }
            None => {
                ui.label("Choose a picture to try it on.");
                "Choose a picture…"
            }
        };
        if ui.add_enabled(!choosing, Button::new(another)).clicked() {
            *pick = Some(Pick::Picture);
        }
    });
    ui.add_space(6.0);
    if !open.settings.contains_key("tags") {
        ui.label("Choose the file that lists the tags first.");
        return;
    }
    if open.picture.is_none() {
        return;
    }
    if open.current().is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Trying it…");
        });
        return;
    }
    let Some((_, result)) = &open.tried else {
        return;
    };
    let tried = match result {
        Ok(tried) => tried,
        Err(why) => {
            let text = RichText::new(format!("It did not work: {why}"));
            ui.add(Label::new(text.color(ui.visuals().warn_fg_color)).wrap());
            return;
        }
    };
    let texture = open.shown.get_or_insert_with(|| {
        let size = [
            tried.picture.width() as usize,
            tried.picture.height() as usize,
        ];
        let pixels = tried.picture.to_rgba8();
        let image = ColorImage::from_rgba_unmultiplied(size, &pixels);
        ui.ctx()
            .load_texture("a tagger's picture", image, TextureOptions::LINEAR)
    });
    // Before the tags, so that it is read however far down they reach.
    small(
        ui,
        "Its best tags, with how sure it is. A grey one is under the threshold and would not be \
         added.",
    );
    if open.ask != Ask::default() {
        small(ui, "If they look wrong, try other answers above.");
    }
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.add(egui::Image::new(&*texture).fit_to_exact_size(egui::Vec2::splat(PICTURE)));
        ui.add_space(12.0);
        ui.vertical(|ui| tags(ui, tried));
    });
}

fn tags(ui: &mut Ui, tried: &Tried) {
    ui.spacing_mut().item_spacing.y = 2.0;
    if let Some((rating, score)) = tried.rating {
        ui.label(format!("Rating: {}  {score:.2}", rating_name(rating)));
        ui.add_space(4.0);
    }
    if tried.tags.is_empty() {
        ui.label("It gave this picture no tags.");
    }
    let dark = ui.visuals().dark_mode;
    for tag in &tried.tags {
        let color = if tag.passes {
            colour(tag.category, dark)
        } else {
            ui.visuals().weak_text_color()
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{:.2}", tag.score))
                    .monospace()
                    .color(color),
            );
            ui.add(Label::new(RichText::new(&tag.name).color(color)).truncate());
        });
    }
}

#[cfg(test)]
mod tests;
