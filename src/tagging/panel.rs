//! The details of the selected pictures, at the side of the window, and the
//! keys that change them.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Color32, Event, Id, Key, Modifiers, RectAlign, RichText};

use crate::library::{Category, Rating, TagId};
use crate::search::Vocabulary;
use crate::selection::Selection;
use crate::suggest::{self, colour};

use super::change::{CATEGORIES, Change, Summary, rating_name};
use super::manager::Manager;
use super::typed::{self, Wanted};
use super::worker::{Files, Request, Worker};

const WIDTH: f32 = 260.0;
const WIDTHS: std::ops::RangeInclusive<f32> = 200.0..=480.0;
/// The keys that rate, in the order of the ratings.
const RATINGS: [(Key, Rating, &str); 4] = [
    (Key::G, Rating::General, "G"),
    (Key::S, Rating::Sensitive, "S"),
    (Key::Q, Rating::Questionable, "Q"),
    (Key::E, Rating::Explicit, "E"),
];
/// Pressed with Cmd, or Ctrl, to give that many stars.
const STARS: [Key; 5] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];
const FAVORITE: Key = Key::H;
const TYPE: Key = Key::T;
const NEXT: Key = Key::N;
/// The most height of the list of suggestions.
const LIST_HEIGHT: f32 = 300.0;

/// What the panel is about: the file shown large, or else the selection.
#[derive(Clone, Copy)]
pub struct Targets<'a> {
    pub files: &'a Arc<[PathBuf]>,
    pub viewing: Option<usize>,
    pub selection: &'a Selection,
}

impl Targets<'_> {
    fn count(&self) -> usize {
        match self.viewing {
            Some(_) => 1,
            None => self.selection.len(),
        }
    }

    fn files(&self) -> Files {
        Files {
            all: Arc::clone(self.files),
            chosen: match self.viewing {
                Some(index) => vec![index],
                None => self.selection.chosen().collect(),
            },
        }
    }

    /// The file to look for the next untagged one after.
    fn place(&self) -> usize {
        // With nothing to go on from, every file is looked at.
        self.viewing
            .or(self.selection.cursor())
            .unwrap_or(self.files.len())
    }

    fn key(&self) -> Asked {
        (
            Arc::as_ptr(self.files).cast::<PathBuf>() as usize,
            self.viewing,
            self.viewing.map_or(self.selection.revision(), |_| 0),
        )
    }
}

/// Which files were last asked about.
type Asked = (usize, Option<usize>, u64);

/// A line of the list of tags.
enum Row {
    Heading(Category),
    Tag(usize),
}

pub struct Panel {
    worker: Worker,
    asked: Option<Asked>,
    /// Of the latest question to the worker.
    number: u64,
    summary: Option<Arc<Summary>>,
    /// What is in the tag box.
    text: String,
    /// Whether the tag box had the keyboard in the last frame.
    typing: bool,
    /// Set to give the tag box the keyboard.
    focus: bool,
    /// The list of suggestions is open, and Esc is its to close.
    suggesting: bool,
    /// A suggestion was picked with the arrows, so Enter takes it.
    picking: bool,
    /// The suggestions last made, and what for.
    suggested: (String, Arc<Vocabulary>, bool, Vec<egui::Suggestion>),
    /// Why parts of what was typed could not be added.
    problems: Vec<String>,
    /// The last thing done, or why it could not be.
    message: String,
    /// How many files the library had read when it was last idle.
    recorded: usize,
    /// The window for managing tags.
    manager: Manager,
}

/// What was written since the last call to [`Panel::written`].
pub use super::change::Written;

impl Panel {
    pub fn start(library: PathBuf, ctx: &egui::Context) -> Self {
        Self {
            worker: Worker::start(library, ctx),
            asked: None,
            number: 0,
            summary: None,
            text: String::new(),
            typing: false,
            focus: false,
            suggesting: false,
            picking: false,
            suggested: Default::default(),
            problems: Vec::new(),
            message: String::new(),
            recorded: 0,
            manager: Manager::default(),
        }
    }

    /// Reads the shown pictures again, after something else changed them.
    pub fn refresh(&mut self) {
        self.asked = None;
    }

    /// What this has written since the last call, for whoever keeps a copy of
    /// the library.
    pub fn written(&mut self) -> Option<Written> {
        let mut news = self.worker.news();
        let written = std::mem::take(&mut news.written);
        drop(news);
        if !written.message.is_empty() {
            self.message.clone_from(&written.message);
        }
        (!written.pictures.is_empty() || written.tags).then_some(written)
    }

    /// The button that opens the window for managing tags.
    pub fn manage_button(&mut self, ui: &mut egui::Ui) {
        ui.toggle_value(&mut self.manager.open, "Manage tags");
    }

    /// Whether that window is open.
    pub fn managing(&self) -> bool {
        self.manager.open
    }

    /// Draws that window, if it is open. Call whether or not the panel is
    /// shown.
    pub fn manage(&mut self, ctx: &egui::Context, vocabulary: &Arc<Vocabulary>) {
        self.manager
            .show(ctx, &self.worker, vocabulary, &mut self.message);
    }

    /// Acts on the keys, taking the ones it uses out of the input. Call before
    /// anything else reads them, and only while the panel is shown or tags are
    /// being managed. `shown` says whether the panel is: only undo and redo
    /// work without it. Returns whether a tag is being typed, so that nothing
    /// else should act on keys.
    pub fn keys(&mut self, ctx: &egui::Context, targets: Targets, shown: bool) -> bool {
        if self.manager.confirming(ctx) {
            return true;
        }
        if self.manager.typing || (shown && self.typing) {
            // Outside the list of suggestions, Esc has already taken the box's
            // focus away. It should do no more.
            if !self.suggesting {
                ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            }
            return true;
        }
        if ctx.memory(|memory| memory.focused().is_some()) {
            return false;
        }
        let count = if shown { targets.count() } else { 0 };
        let mut used = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = *event
                else {
                    return true;
                };
                let command = modifiers.command || modifiers.ctrl;
                let ours = match key {
                    Key::Z | Key::Y => command && !modifiers.alt,
                    _ if STARS.contains(&key) => command && !modifiers.alt && count > 0,
                    _ if command || modifiers.alt || modifiers.shift => false,
                    TYPE => count > 0,
                    NEXT => shown && !targets.files.is_empty(),
                    FAVORITE => count > 0,
                    _ => count > 0 && RATINGS.iter().any(|&(rating, ..)| rating == key),
                };
                if ours {
                    used.push((key, modifiers.shift));
                }
                !ours
            });
        });
        for (key, shift) in used {
            match key {
                Key::Z if shift => self.worker.ask(Request::Redo),
                Key::Z => self.worker.ask(Request::Undo),
                Key::Y => self.worker.ask(Request::Redo),
                TYPE => {
                    self.focus = true;
                    // Or the t would be typed into the box it opens.
                    ctx.input_mut(|input| {
                        input.events.retain(
                            |event| !matches!(event, Event::Text(t) if t.eq_ignore_ascii_case("t")),
                        );
                    });
                }
                NEXT => self.next(targets),
                FAVORITE => self.apply(Change::Favorite, targets),
                _ => {
                    if let Some(stars) = STARS.iter().position(|&star| star == key) {
                        self.apply(Change::Stars(stars as u8 + 1), targets);
                    } else if let Some(&(_, rating, _)) =
                        RATINGS.iter().find(|&&(rating, ..)| rating == key)
                    {
                        self.apply(Change::Rating(rating), targets);
                    }
                }
            }
        }
        self.focus
    }

    fn apply(&mut self, change: Change, targets: Targets) {
        self.worker.ask(Request::Apply(change, targets.files()));
    }

    fn next(&mut self, targets: Targets) {
        self.worker.ask(Request::Next {
            all: Arc::clone(targets.files),
            from: targets.place(),
        });
    }

    /// Draws the panel. `vocabulary` holds the tags to suggest, and `recorded` is how many files the library has read,
    /// or `None` while it is still busy. Returns a file to move to.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        vocabulary: &Arc<Vocabulary>,
        recorded: Option<usize>,
    ) -> Option<usize> {
        // What was not in the library may be now.
        if let Some(recorded) = recorded
            && recorded != self.recorded
        {
            self.recorded = recorded;
            self.refresh();
        }
        let key = targets.key();
        if self.asked != Some(key) {
            self.asked = Some(key);
            self.number += 1;
            self.worker.ask(Request::Show(self.number, targets.files()));
        }

        let mut go = None;
        let (undoes, redoes) = {
            let mut news = self.worker.news();
            if let Some((number, summary)) = &news.summary
                && *number == self.number
            {
                self.summary = Some(Arc::clone(summary));
            }
            if let Some(error) = news.error.take() {
                self.message = error;
            }
            // Not if the user has moved somewhere else meanwhile.
            if let Some(found) = news.found.take()
                && found.from.as_ref() == targets.files.get(targets.place())
            {
                match found.next {
                    Some(next) => go = targets.files.iter().position(|file| *file == next),
                    None => "There are no other untagged pictures.".clone_into(&mut self.message),
                }
            }
            (news.undoes.clone(), news.redoes.clone())
        };

        let width = egui::Panel::right("details")
            .resizable(true)
            .default_size(WIDTH)
            .size_range(WIDTHS);
        width.show(ui, |ui| {
            self.history(ui, targets, undoes, redoes);
            ui.separator();
            self.details(ui, targets, vocabulary);
            ui.take_available_space();
        });
        go
    }

    /// Undo, redo, the way on to the next untagged picture, and what was just
    /// done.
    fn history(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        undoes: Option<String>,
        redoes: Option<String>,
    ) {
        ui.horizontal(|ui| {
            let undo = ui.add_enabled(undoes.is_some(), egui::Button::new("Undo"));
            if let Some(what) = undoes
                && undo.on_hover_text(format!("{what} (Cmd/Ctrl+Z)")).clicked()
            {
                self.worker.ask(Request::Undo);
            }
            let redo = ui.add_enabled(redoes.is_some(), egui::Button::new("Redo"));
            if let Some(what) = redoes
                && redo
                    .on_hover_text(format!("{what} (Cmd/Ctrl+Shift+Z)"))
                    .clicked()
            {
                self.worker.ask(Request::Redo);
            }
            if ui
                .button("Next untagged")
                .on_hover_text("N, or Cmd/Ctrl+Enter in the tag box")
                .clicked()
            {
                self.next(targets);
            }
        });
        if !self.message.is_empty() {
            ui.add(egui::Label::new(RichText::new(&self.message).weak()).wrap());
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, targets: Targets, vocabulary: &Arc<Vocabulary>) {
        let count = targets.count();
        if count == 0 {
            self.typing = false;
            self.focus = false;
            ui.label("Select pictures to tag them.");
            return;
        }
        let name = targets
            .viewing
            .or_else(|| targets.selection.chosen().next())
            .and_then(|index| targets.files.get(index))
            .and_then(|file| file.file_name());
        match name {
            Some(name) if count == 1 => {
                let name = name.to_string_lossy();
                ui.add(egui::Label::new(RichText::new(name.as_ref()).strong()).truncate())
                    .on_hover_text(name.as_ref());
            }
            _ => {
                ui.strong(format!("{count} pictures"));
            }
        }
        let summary = self.summary.clone().unwrap_or_default();
        if summary.unknown > 0 {
            ui.weak(format!("{} not in the library yet", summary.unknown));
        }
        self.marks(ui, targets, &summary);
        self.tag_box(ui, targets, vocabulary);
        self.tags(ui, targets, &summary);
    }

    /// Rating, stars and favourite.
    fn marks(&mut self, ui: &mut egui::Ui, targets: Targets, summary: &Summary) {
        ui.horizontal(|ui| {
            ui.label("Rating");
            for (_, rating, letter) in RATINGS {
                let on = summary.rating == Some(Some(rating));
                let hover = format!("{} ({letter})", rating_name(rating));
                if ui
                    .selectable_label(on, letter)
                    .on_hover_text(hover)
                    .clicked()
                {
                    self.apply(Change::Rating(rating), targets);
                }
            }
            if summary.rating.is_none() && summary.pictures > 1 {
                ui.weak("mixed");
            }
        });
        ui.horizontal(|ui| {
            ui.label("Stars");
            let stars = summary.stars.unwrap_or(0);
            ui.spacing_mut().item_spacing.x = 0.0;
            for number in 1..=5u8 {
                let star = if number <= stars { "★" } else { "☆" };
                let button = egui::Button::new(RichText::new(star).size(16.0)).frame(false);
                if ui
                    .add(button)
                    .on_hover_text(format!("Cmd/Ctrl+{number}"))
                    .clicked()
                {
                    self.apply(Change::Stars(number), targets);
                }
            }
            if summary.stars.is_none() && summary.pictures > 1 {
                ui.add_space(6.0);
                ui.weak("mixed");
            }
        });
        let all = summary.pictures > 0 && summary.favorites == summary.pictures;
        let mut text = "♥ Favorite".to_owned();
        if !all && summary.favorites > 0 {
            text = format!("{text} ({} of {})", summary.favorites, summary.pictures);
        }
        if ui.selectable_label(all, text).on_hover_text("H").clicked() {
            self.apply(Change::Favorite, targets);
        }
    }

    /// The box for new tags, and what it suggests while typing. Tab takes a
    /// suggestion. Enter adds what is typed, unless the arrows were used to
    /// pick one.
    fn tag_box(&mut self, ui: &mut egui::Ui, targets: Targets, vocabulary: &Arc<Vocabulary>) {
        let id = Id::unique("tag box");
        if self.suggesting {
            self.picking |= ui.input(|input| {
                input.key_pressed(Key::ArrowUp) || input.key_pressed(Key::ArrowDown)
            });
        }
        let take = if self.picking {
            vec![Key::Tab, Key::Enter]
        } else {
            vec![Key::Tab]
        };
        let edit = egui::TextEdit::singleline(&mut self.text)
            .hint_text("Add tags (T)")
            .desired_width(f32::INFINITY);
        // Asked for in every frame, so kept until the word or the tags change.
        let suggested = &mut self.suggested;
        let dark = ui.visuals().dark_mode;
        let output = egui::CompletionPopup::new(id)
            .align(RectAlign::BOTTOM_START)
            .max_height(LIST_HEIGHT)
            .accept_keys(take)
            .show(ui, edit, |query| {
                if suggested.0 != query.word
                    || !Arc::ptr_eq(&suggested.1, vocabulary)
                    || suggested.2 != dark
                {
                    let found = suggestions(vocabulary, query.word, dark);
                    *suggested = (query.word.to_owned(), Arc::clone(vocabulary), dark, found);
                }
                suggested.3.clone()
            });
        self.suggesting = output.is_open;
        let response = &output.text_edit.response.response;
        if response.changed() || output.accepted.is_some() {
            self.picking = false;
        }
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        // The box gives up the keyboard at Enter. It is taken back, to type
        // more, and nothing else is to see the key.
        let entered = response.lost_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        let onward = response.has_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter));
        if entered {
            response.request_focus();
        }
        if entered || onward {
            self.add(targets);
        }
        if onward {
            self.next(targets);
        }
        self.typing = entered || response.has_focus();
        for problem in &self.problems {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
    }

    /// Adds what is in the box. What could not be added stays there.
    fn add(&mut self, targets: Targets) {
        let (wanted, problems) = typed::parse(&self.text);
        self.problems = problems;
        if self.problems.is_empty() {
            self.text.clear();
        }
        if !wanted.is_empty() {
            self.apply(Change::Add(wanted), targets);
        }
    }

    fn tags(&mut self, ui: &mut egui::Ui, targets: Targets, summary: &Summary) {
        ui.separator();
        if summary.tags.is_empty() {
            if summary.pictures > 0 {
                ui.weak("No tags yet.");
            }
            return;
        }
        let mut rows = Vec::with_capacity(summary.tags.len() + CATEGORIES.len());
        let mut category = None;
        for (index, (tag, _)) in summary.tags.iter().enumerate() {
            if category != Some(tag.category) {
                category = Some(tag.category);
                rows.push(Row::Heading(tag.category));
            }
            rows.push(Row::Tag(index));
        }
        let mut change = None;
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            rows.len(),
            |ui, visible| {
                for row in &rows[visible] {
                    match *row {
                        Row::Heading(category) => {
                            heading(ui, category);
                        }
                        Row::Tag(index) => {
                            let (tag, count) = &summary.tags[index];
                            let colour = colour(tag.category, ui.visuals().dark_mode);
                            change =
                                tag_row(ui, tag.id, &tag.name, colour, *count, summary.pictures)
                                    .or(change.take());
                        }
                    }
                }
            },
        );
        if let Some(change) = change {
            self.apply(change, targets);
        }
    }
}

fn heading(ui: &mut egui::Ui, category: Category) {
    let name = match category {
        Category::Artist => "Artist",
        Category::Series => "Series",
        Category::Character => "Character",
        Category::General => "General",
        Category::Meta => "Meta",
    };
    ui.horizontal(|ui| {
        ui.set_min_height(ui.spacing().interact_size.y);
        ui.label(RichText::new(name).weak().small());
    });
}

/// One tag, and what to do if one of its buttons is pressed. `count` of the
/// `pictures` shown have it.
fn tag_row(
    ui: &mut egui::Ui,
    tag: TagId,
    name: &str,
    colour: Color32,
    count: usize,
    pictures: usize,
) -> Option<Change> {
    let mut change = None;
    ui.horizontal(|ui| {
        if ui.small_button("×").on_hover_text("Remove").clicked() {
            change = Some(Change::Remove(tag));
        }
        if count < pictures {
            if ui
                .small_button("+")
                .on_hover_text("Add to all of them")
                .clicked()
            {
                change = Some(Change::Add(vec![Wanted {
                    name: name.to_owned(),
                    category: None,
                }]));
            }
            ui.weak(format!("{count}/{pictures}"));
        }
        ui.add(egui::Label::new(RichText::new(name).color(colour)).truncate())
            .on_hover_text(name);
    });
    change
}

/// The tags that fit the word being typed, which may start with a category.
pub(super) fn suggestions(
    vocabulary: &Vocabulary,
    word: &str,
    dark: bool,
) -> Vec<egui::Suggestion> {
    let (category, name) = typed::split_category(word);
    let prefix = &word[..word.len() - name.len()];
    // More are asked for than shown when only one category will do.
    let most = if category.is_some() {
        usize::MAX
    } else {
        suggest::MOST
    };
    suggest::tags(vocabulary, name, most)
        .into_iter()
        .filter(|found| category.is_none() || found.category == category)
        .take(suggest::MOST)
        .map(|mut found| {
            found.insert = format!("{prefix}{} ", found.insert);
            suggest::line(found, dark)
        })
        .collect()
}
