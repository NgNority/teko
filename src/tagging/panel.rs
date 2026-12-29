//! The details of the selected pictures, at the side of the window, and the
//! keys that change them.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Color32, Event, Id, Key, Layout, Margin, Modifiers, RectAlign, RichText, vec2,
};

use crate::icons::{Icon, IconButton};
use crate::library::{Category, PictureId, Rating, TagId};
use crate::panels::{Panels, Side};
use crate::search::Vocabulary;
use crate::selection::Selection;
use crate::suggest::{self, colour};
use crate::tag_menu::{self, Choice};

use super::change::{CATEGORIES, Change, Summary};
use super::manager::Manager;
use super::typed::{self, Wanted};
use super::worker::{Files, Request, Worker};

/// The space between the panel's edges and what is in it.
const MARGIN: i8 = 10;
/// The height of the panel's top row, and of the rows for stars and favourite.
const ROW: f32 = 26.0;
/// The room kept at the right of the list of tags for its scroll bar, so that
/// it does not cover the buttons there.
const SCROLL_BAR: f32 = 8.0;
/// The most lines of what was just done.
const MESSAGE_ROWS: usize = 3;
/// Below this height of the panel, what was just done gets one line only.
const SHORT: f32 = 360.0;
/// The least height of the list of tags. In a window too short for that, the
/// panel scrolls as a whole.
const TAGS_HEIGHT: f32 = 96.0;
/// The keys that rate, in the order of the ratings.
pub const RATINGS: [(Key, Rating, &str, &str); 4] = [
    (Key::G, Rating::General, "General", "G"),
    (Key::S, Rating::Sensitive, "Sensitive", "S"),
    (Key::Q, Rating::Questionable, "Questionable", "Q"),
    (Key::E, Rating::Explicit, "Explicit", "E"),
];
/// Pressed with Cmd, or Ctrl, to give that many stars.
const STARS: [Key; 5] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];
const FAVORITE: Key = Key::H;
const TYPE: Key = Key::T;
const NEXT: Key = Key::N;
/// What pointing at a tagger's mark on a tag or a rating says.
const KEEP: &str = "Added by the tagger. Click to keep it as your own.";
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

    fn key(&self) -> Shown {
        (
            Arc::as_ptr(self.files).cast::<PathBuf>() as usize,
            self.viewing,
            self.viewing.map_or(self.selection.revision(), |_| 0),
        )
    }
}

/// What the panel asks of the rest of the app.
#[derive(Default)]
pub struct Asked {
    /// A file to move to.
    pub go: Option<usize>,
    /// A tag for the search.
    pub search: Option<ForSearch>,
}

/// A tag to add to the search, or to leave out of it.
#[derive(Debug, PartialEq)]
pub struct ForSearch {
    pub tag: String,
    pub exclude: bool,
    /// It was asked for by the button before the tag, not from its menu.
    pub button: bool,
}

/// Whether a tag is queued for the search, and if so whether to leave it out.
pub type Queued<'a> = &'a dyn Fn(&str) -> Option<bool>;

/// Which files were last asked about.
type Shown = (usize, Option<usize>, u64);

/// A line of the list of tags.
enum Row {
    Heading(Category),
    Tag(usize),
}

pub struct Panel {
    worker: Worker,
    asked: Option<Shown>,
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
        (!written.pictures.is_empty() || written.tags || written.queue).then_some(written)
    }

    /// The pictures asked for with [`Self::ask_to_tag`], for the background
    /// tagging, since the last call.
    pub fn found_to_tag(&mut self) -> Vec<PictureId> {
        std::mem::take(&mut self.worker.news().to_tag)
    }

    /// Opens the window for managing tags, with the tag named `tag` chosen if
    /// one is given.
    pub fn open_manager(&mut self, ctx: &egui::Context, tag: Option<String>) {
        self.manager.open(ctx, &self.worker, tag);
    }

    /// Whether that window is open.
    pub fn managing(&self) -> bool {
        self.manager.is_open()
    }

    /// Draws that window, if it is open. It takes every key while it is, so
    /// call this before anything else reads them, whether or not the panel is
    /// shown.
    pub fn manage(&mut self, ctx: &egui::Context, vocabulary: &Arc<Vocabulary>) {
        self.manager
            .show(ctx, &self.worker, vocabulary, &mut self.message);
    }

    /// Acts on the keys, taking the ones it uses out of the input. Call before
    /// anything else reads them, and only while no window is over the panel.
    /// `shown` says whether the panel is, or the menu on a picture: only undo
    /// and redo work without them. Returns whether a tag is being typed, so
    /// that nothing else should act on keys.
    pub fn keys(&mut self, ctx: &egui::Context, targets: Targets, shown: bool) -> bool {
        if shown && self.typing {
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
        let mut history = Vec::new();
        let mut used = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                if let Some(request) = history_key(event) {
                    history.push(request);
                    return false;
                }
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
                    _ if STARS.contains(&key) => command && !modifiers.alt && count > 0,
                    _ if command || modifiers.alt || modifiers.shift => false,
                    TYPE => count > 0,
                    NEXT => shown && !targets.files.is_empty(),
                    FAVORITE => count > 0,
                    _ => count > 0 && RATINGS.iter().any(|&(rating, ..)| rating == key),
                };
                if ours {
                    used.push(key);
                }
                !ours
            });
        });
        for request in history {
            self.worker.ask(request);
        }
        for key in used {
            match key {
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
                    } else if let Some(&(_, rating, ..)) =
                        RATINGS.iter().find(|&&(rating, ..)| rating == key)
                    {
                        self.apply(Change::Rating(rating), targets);
                    }
                }
            }
        }
        self.focus
    }

    /// Does `change` to the targets, as one step of the undo history.
    pub fn apply(&mut self, change: Change, targets: Targets) {
        self.worker.ask(Request::Apply(change, targets.files()));
    }

    /// Takes off what taggers gave the targets.
    pub fn remove_automatic(&mut self, targets: Targets) {
        self.worker.ask(Request::RemoveAutomatic(targets.files()));
    }

    /// Finds the pictures of the targets, which [`Self::found_to_tag`] then gives.
    pub fn ask_to_tag(&mut self, targets: Targets) {
        self.worker.ask(Request::ToTag(targets.files()));
    }

    fn next(&mut self, targets: Targets) {
        self.worker.ask(Request::Next {
            all: Arc::clone(targets.files),
            from: targets.place(),
        });
    }

    /// Draws the panel. `vocabulary` holds the tags to suggest, and `recorded` is how many files the library has read,
    /// or `None` while it is still busy. `queued` says which tags are queued for the search.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        vocabulary: &Arc<Vocabulary>,
        recorded: Option<usize>,
        queued: Queued,
        panels: &mut Panels,
    ) -> Asked {
        // What was not in the library may be now.
        if let Some(recorded) = recorded
            && recorded != self.recorded
        {
            self.recorded = recorded;
            self.refresh();
        }
        self.ask_about(targets);

        let mut asked = Asked::default();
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
                    Some(next) => asked.go = targets.files.iter().position(|file| *file == next),
                    None => "There are no other untagged pictures.".clone_into(&mut self.message),
                }
            }
            (news.undoes.clone(), news.redoes.clone())
        };

        let frame =
            egui::Frame::side_top_panel(ui.style()).inner_margin(Margin::symmetric(MARGIN, 4));
        panels.show(ui, Side::Tags, Some(frame), |ui| {
            self.header(ui, targets, undoes, redoes);
            ui.separator();
            self.footer(ui, targets);
            egui::ScrollArea::vertical()
                .id_salt("details")
                .auto_shrink(false)
                .show(ui, |ui| {
                    asked.search = self.details(ui, targets, vocabulary, queued);
                });
        });
        asked
    }

    fn ask_about(&mut self, targets: Targets) {
        let key = targets.key();
        if self.asked != Some(key) {
            self.asked = Some(key);
            self.number += 1;
            self.worker.ask(Request::Show(self.number, targets.files()));
        }
    }

    /// What the targets have, or `None` while the library has yet to say. It
    /// is for the menu on a picture, which is there while the panel is hidden.
    pub fn summary(&mut self, targets: Targets) -> Option<Arc<Summary>> {
        self.ask_about(targets);
        let news = self.worker.news();
        let (number, summary) = news.summary.as_ref()?;
        (*number == self.number).then(|| Arc::clone(summary))
    }

    /// Call in a frame that does not show the panel, so that its box for tags
    /// no longer counts as being typed in.
    pub fn hidden(&mut self) {
        self.typing = false;
        self.focus = false;
    }

    /// The file name or number of pictures, with undo and redo beside it.
    fn header(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        undoes: Option<String>,
        redoes: Option<String>,
    ) {
        let size = vec2(ui.available_width(), ROW);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let redo = history_button(ui, Icon::Redo, "Redo", redoes, "Cmd/Ctrl+Shift+Z");
            if redo {
                self.worker.ask(Request::Redo);
            }
            let undo = history_button(ui, Icon::Undo, "Undo", undoes, "Cmd/Ctrl+Z");
            if undo {
                self.worker.ask(Request::Undo);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                title(ui, targets);
            });
        });
    }

    /// What was just done, and the way on to the next untagged picture, along
    /// the bottom of the panel.
    fn footer(&mut self, ui: &mut egui::Ui, targets: Targets) {
        let frame = egui::Frame::new().inner_margin(Margin {
            top: 6,
            bottom: 4,
            ..Margin::ZERO
        });
        let rows = if ui.available_height() < SHORT {
            1
        } else {
            MESSAGE_ROWS
        };
        egui::Panel::bottom("details footer")
            .resizable(false)
            .frame(frame)
            .show(ui, |ui| {
                if !self.message.is_empty() {
                    message(ui, &self.message, rows);
                }
                let size = vec2(ui.available_width(), 28.0);
                if ui
                    .add_sized(size, egui::Button::new("Next untagged (N)"))
                    .on_hover_text("N, or Cmd/Ctrl+Enter in the tag box")
                    .clicked()
                {
                    self.next(targets);
                }
            });
    }

    /// Returns a tag for the search, if one was asked for.
    fn details(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        vocabulary: &Arc<Vocabulary>,
        queued: Queued,
    ) -> Option<ForSearch> {
        if targets.count() == 0 {
            self.typing = false;
            self.focus = false;
            ui.label("Select pictures to tag them.");
            return None;
        }
        let summary = self.summary.clone().unwrap_or_default();
        if summary.unknown > 0 {
            ui.weak(format!("{} not in the library yet", summary.unknown));
        }
        self.rating(ui, targets, &summary);
        ui.separator();
        self.stars(ui, targets, &summary);
        ui.separator();
        self.favorite(ui, targets, &summary);
        ui.separator();
        section(ui, "Tags");
        self.tag_box(ui, targets, vocabulary);
        self.tags(ui, targets, &summary, queued)
    }

    /// The four ratings, two to a row.
    fn rating(&mut self, ui: &mut egui::Ui, targets: Targets, summary: &Summary) {
        ui.horizontal(|ui| {
            section(ui, "Rating");
            if summary.rating.is_none() && summary.pictures > 1 {
                ui.weak("mixed");
            }
            if targets.count() == 1
                && summary.rating_given
                && let Some(Some(rating)) = summary.rating
                && keep_button(ui, "by tagger", "Keep the rating as your own")
            {
                // The rating it has, which keeps it.
                self.apply(Change::Rating(rating), targets);
            }
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            // "Questionable" has to fit in half of the narrowest panel.
            ui.spacing_mut().button_padding.x = 2.0;
            let width = (ui.available_width() - 4.0) / 2.0;
            for pair in RATINGS.chunks(2) {
                ui.horizontal(|ui| {
                    for &(_, rating, name, letter) in pair {
                        let on = summary.rating == Some(Some(rating));
                        let button = egui::Button::new(name).selected(on);
                        if ui
                            .add_sized([width, ROW], button)
                            .on_hover_text(format!("{name} ({letter})"))
                            .clicked()
                        {
                            self.apply(Change::Rating(rating), targets);
                        }
                    }
                });
            }
        });
    }

    fn stars(&mut self, ui: &mut egui::Ui, targets: Targets, summary: &Summary) {
        let mixed = summary.stars.is_none() && summary.pictures > 1;
        let note = mixed.then(|| "mixed".to_owned());
        mark_row(ui, "Stars", note, |ui| {
            let stars = summary.stars.unwrap_or(0);
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding.x = 0.0;
            // From the right, so the fifth star comes first.
            for number in (1..=5u8).rev() {
                let on = number <= stars;
                let mut star = RichText::new(if on { "★" } else { "☆" }).size(17.0);
                if on {
                    star = star.color(gold(ui.visuals().dark_mode));
                }
                let button = egui::Button::new(star)
                    .frame(false)
                    .min_size(vec2(20.0, ROW));
                if ui
                    .add(button)
                    .on_hover_text(format!("Cmd/Ctrl+{number}"))
                    .clicked()
                {
                    self.apply(Change::Stars(number), targets);
                }
            }
        });
    }

    fn favorite(&mut self, ui: &mut egui::Ui, targets: Targets, summary: &Summary) {
        let all = summary.pictures > 0 && summary.favorites == summary.pictures;
        let note = (!all && summary.favorites > 0)
            .then(|| format!("{} of {}", summary.favorites, summary.pictures));
        mark_row(ui, "Favorite", note, |ui| {
            let mut heart = RichText::new(if all { "♥" } else { "♡" }).size(18.0);
            if all {
                heart = heart.color(rose(ui.visuals().dark_mode));
            }
            let button = egui::Button::new(heart)
                .frame(false)
                .min_size(vec2(ROW, ROW));
            let response = ui.add(button);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, true, all, "Favorite")
            });
            if response.on_hover_text("Favorite (H)").clicked() {
                self.apply(Change::Favorite, targets);
            }
        });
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
            .margin(Margin::symmetric(10, 4))
            // As tall as the search box.
            .min_size(vec2(0.0, 28.0))
            .align(egui::Align2::LEFT_CENTER)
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
        let opened = std::mem::take(&mut self.focus);
        if opened {
            response.request_focus();
        }
        // It may be out of sight in a short window.
        if opened || response.changed() {
            response.scroll_to_me(None);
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

    /// The tags of the pictures. Returns one for the search, if asked for.
    fn tags(
        &mut self,
        ui: &mut egui::Ui,
        targets: Targets,
        summary: &Summary,
        queued: Queued,
    ) -> Option<ForSearch> {
        if summary.tags.is_empty() {
            if summary.pictures > 0 {
                ui.weak("No tags yet.");
            }
            return None;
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
        let mut chosen = None;
        let mut pressed_for = None;
        // With several pictures, a tag can already have a "+" that adds it to
        // all of them, and a second one would be confusing.
        let searching = targets.count() == 1;
        let height = ui.spacing().interact_size.y;
        let room = ui.available_height().max(TAGS_HEIGHT);
        ui.spacing_mut().scroll.floating_allocated_width = SCROLL_BAR;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(room)
            .min_scrolled_height(room)
            .show_rows(ui, height, rows.len(), |ui, visible| {
                for row in &rows[visible] {
                    match *row {
                        Row::Heading(category) => {
                            heading(ui, category);
                        }
                        Row::Tag(index) => {
                            let (tag, count) = &summary.tags[index];
                            let colour = colour(tag.category, ui.visuals().dark_mode);
                            let of = Of {
                                count: *count,
                                pictures: summary.pictures,
                                sure: summary
                                    .sure
                                    .get(&tag.id)
                                    .copied()
                                    .filter(|_| targets.count() == 1),
                            };
                            let search = searching.then(|| queued(&tag.name));
                            let (pressed, row) = tag_row(ui, tag.id, &tag.name, colour, of, search);
                            change = pressed.change.or(change.take());
                            if let Some(exclude) = pressed.search {
                                pressed_for = Some(ForSearch {
                                    tag: tag.name.clone(),
                                    exclude,
                                    button: true,
                                });
                            }
                            let menu = Id::unique(("panel tag menu", &tag.name));
                            if let Some(choice) = tag_menu::show(&row, menu) {
                                chosen = Some((choice, tag.name.clone()));
                            }
                        }
                    }
                }
            });
        if let Some(change) = change {
            self.apply(change, targets);
        }
        let Some((choice, name)) = chosen else {
            return pressed_for;
        };
        let exclude = match choice {
            Choice::Add => false,
            Choice::LeaveOut => true,
            Choice::Edit => {
                self.open_manager(ui.ctx(), Some(name));
                return None;
            }
        };
        Some(ForSearch {
            tag: name,
            exclude,
            button: false,
        })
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
        ui.label(RichText::new(name).weak().size(11.0));
    });
}

/// Who has a tag among the pictures shown.
struct Of {
    /// How many of the `pictures` have it.
    count: usize,
    pictures: usize,
    /// How sure the tagger that gave it was, in percent, if one did and there
    /// is one picture.
    sure: Option<u8>,
}

/// A tagger's mark, in grey. Returns whether it was clicked, to keep what it
/// marks. `label` is what it is called for those who cannot see it.
fn keep_button(ui: &mut egui::Ui, text: &str, label: &str) -> bool {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(5.0, 0.0);
        let height = ui.spacing().interact_size.y;
        let button = egui::Button::new(RichText::new(text).size(12.0).weak())
            .frame_when_inactive(false)
            .corner_radius(5)
            .min_size(vec2(0.0, height));
        let response = ui.add(button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        response.on_hover_text(KEEP).clicked()
    })
    .inner
}

/// What was pressed on a tag's row.
#[derive(Default)]
struct Pressed {
    change: Option<Change>,
    /// A button for the search, and whether it is the one that leaves out.
    search: Option<bool>,
}

/// One tag: what was pressed on it, and its whole row. With `search` it has the
/// buttons for the search, one shown as pressed if the tag is queued.
fn tag_row(
    ui: &mut egui::Ui,
    tag: TagId,
    name: &str,
    colour: Color32,
    of: Of,
    search: Option<Option<bool>>,
) -> (Pressed, egui::Response) {
    let Of {
        count,
        pictures,
        sure,
    } = of;
    let mut change = None;
    let mut for_search = None;
    let height = ui.spacing().interact_size.y;
    let size = vec2(ui.available_width(), height);
    let row = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let remove = IconButton {
            icon: Icon::Close,
            name: "Remove",
            size: vec2(22.0, height),
            icon_size: 12.0,
            selected: false,
            frame: false,
        };
        if remove.show(ui).clicked() {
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
        if let Some(sure) = sure
            && keep_button(ui, &format!("{sure}%"), &format!("Keep {name} as your own"))
        {
            change = Some(Change::Keep(tag));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if let Some(on) = search {
                for_search = tag_menu::buttons(ui, on);
                ui.add_space(2.0);
            }
            // A name that is cut off is shown whole on pointing at it.
            ui.add(egui::Label::new(RichText::new(name).color(colour)).truncate());
        });
    });
    let pressed = Pressed {
        change,
        search: for_search,
    };
    (pressed, row.response)
}

/// What was just done. A long one is cut short, and shown whole on pointing at
/// it.
fn message(ui: &mut egui::Ui, text: &str, rows: usize) {
    let mut job = LayoutJob::simple(
        text.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().weak_text_color(),
        ui.available_width(),
    );
    job.wrap.max_rows = rows;
    ui.add(egui::Label::new(job).wrap());
}

/// The file name, or how many pictures the panel is about.
fn title(ui: &mut egui::Ui, targets: Targets) {
    let count = targets.count();
    let name = targets
        .viewing
        .or_else(|| targets.selection.chosen().next())
        .and_then(|index| targets.files.get(index))
        .and_then(|file| file.file_name());
    match name {
        Some(name) if count == 1 => {
            let name = RichText::new(name.to_string_lossy()).strong();
            ui.add(egui::Label::new(name).truncate());
        }
        _ if count == 0 => {
            ui.strong("Tags");
        }
        _ => {
            ui.add(
                egui::Label::new(RichText::new(format!("{count} pictures")).strong()).truncate(),
            );
        }
    }
}

/// What a key asks of the history of changes: Cmd or Ctrl+Z takes the last one
/// back, and with Shift, or with Y, it is done again.
pub(super) fn history_key(event: &Event) -> Option<Request> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = *event
    else {
        return None;
    };
    if !(modifiers.command || modifiers.ctrl) || modifiers.alt {
        return None;
    }
    match key {
        Key::Z if modifiers.shift => Some(Request::Redo),
        Key::Z => Some(Request::Undo),
        Key::Y => Some(Request::Redo),
        _ => None,
    }
}

/// Undo or redo, as an icon. `what` it would take back or do again is told on
/// pointing at it. Returns whether it was pressed.
pub(super) fn history_button(
    ui: &mut egui::Ui,
    icon: Icon,
    name: &'static str,
    what: Option<String>,
    keys: &str,
) -> bool {
    ui.add_enabled_ui(what.is_some(), |ui| {
        let button = IconButton {
            icon,
            name,
            size: vec2(28.0, ROW),
            icon_size: 15.0,
            selected: false,
            frame: false,
        };
        let hover = what.map(|what| format!("{what} ({keys})"));
        button
            .show_hovering(ui, hover.as_deref().unwrap_or(name))
            .clicked()
    })
    .inner
}

/// The label over one part of the panel.
fn section(ui: &mut egui::Ui, name: &str) {
    let colour = ui.visuals().widgets.inactive.fg_stroke.color;
    ui.label(RichText::new(name).size(12.0).color(colour));
}

/// A part of the panel on one row: its label at the left, with a `note` about
/// several pictures, and what `add` draws at the right, from the right.
fn mark_row(ui: &mut egui::Ui, name: &str, note: Option<String>, add: impl FnOnce(&mut egui::Ui)) {
    let size = vec2(ui.available_width(), ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        section(ui, name);
        if let Some(note) = note {
            ui.weak(note);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

/// The colour of a star that is given.
fn gold(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 215, 110)
    } else {
        Color32::from_rgb(166, 120, 0)
    }
}

/// The colour of the heart of a favourite.
pub fn rose(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 125, 146)
    } else {
        Color32::from_rgb(196, 36, 74)
    }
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

#[cfg(test)]
mod tests;
