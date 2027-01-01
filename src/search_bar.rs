//! The search in the top bar: a box for what is searched for, with suggestions
//! while typing and how many were found, then the button that empties it, the
//! saved searches and the order. What is wrong with a search is said under the box.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::text::{CCursor, CCursorRange, CharIndex};
use eframe::egui::{
    self, Align, Event, Id, IdSalt, Key, Layout, Margin, Modifiers, Rect, RectAlign, Stroke,
    StrokeKind, Vec2, vec2,
};

use crate::history::History;
use crate::icons::{Icon, IconButton};
use crate::indexer::Listing;
use crate::number::grouped;
use crate::saved_menu::SavedMenu;
use crate::search::{By, Order, Problem, Vocabulary, order_terms, with_term, with_terms};
use crate::searcher::{Changes, Query, Results, Searcher};
use crate::suggest;

/// The text field, so that it can be given the keys.
const FIELD: &str = "search";
/// With less room than this for the box and what follows it, the sort picker
/// is made narrower.
const NARROW: f32 = 440.0;
/// A box narrower than this gives only the number of results.
const SHORT: f32 = 240.0;
/// A box at least this wide has room to say that Enter searches again.
const LONG: f32 = 360.0;
/// The most height of the list of suggestions.
const LIST_HEIGHT: f32 = 340.0;
/// What the sort picker offers, by name and by what follows `order:`.
const SORTS: [(&str, &str); 13] = [
    ("Date added", "added"),
    ("File date", "date"),
    ("Name", "name"),
    ("File size", "filesize"),
    ("Width", "width"),
    ("Height", "height"),
    ("Megapixels", "mpixels"),
    ("Shape", "landscape"),
    ("Tag count", "tagcount"),
    ("Length", "duration"),
    ("Stars", "stars"),
    ("Date tagged", "tagged"),
    ("Random", "random"),
];
/// The order without an `order:`.
const FOLDER_ORDER: &str = "Folder order";

/// A change to what the grid should show.
pub enum Change {
    /// Every file: nothing is searched for.
    All,
    /// What a search found. `new` if the text changed since the last one.
    Found { results: Results, new: bool },
}

/// How a search came to be run, for the list of past ones.
enum Run {
    /// Typed, or picked from the saved ones.
    Whole,
    /// Made by clicking a tag while `from` was searched for.
    Tag { from: String },
}

pub struct SearchBar {
    searcher: Searcher,
    saved: SavedMenu,
    text: String,
    /// The text of the search last asked for, and its number.
    asked: String,
    number: u64,
    /// The number of the last search answered, and of the last one that found
    /// something to show.
    answered: u64,
    shown: u64,
    seed: u64,
    history: History,
    /// A search that has been run, to remember once it is known that nothing is
    /// wrong with it.
    to_remember: Option<(String, Run)>,
    /// The listing that results are places in.
    listing: Option<Arc<Listing>>,
    problems: Vec<Problem>,
    /// The box was emptied, which the grid has not been told.
    cleared: bool,
    /// Search again, though the text is the same.
    again: bool,
    /// The list of suggestions is open, and has the arrow keys.
    open: bool,
    /// The word being typed, as bytes of the text, while suggestions are shown
    /// for it.
    typing: Option<Range<usize>>,
    /// A search gone back to, for which nothing is suggested until it is
    /// changed: the arrows are still going through past searches.
    recalled: Option<String>,
    /// The suggestions last made, and what for.
    suggested: (String, Arc<Vocabulary>, Vec<egui::Suggestion>),
}

impl SearchBar {
    /// Searches the library in `file`.
    pub fn new(file: PathBuf, history: Option<PathBuf>, ctx: &egui::Context) -> Self {
        let saved = SavedMenu::new(file.clone(), ctx);
        let ctx = ctx.clone();
        let searcher = Searcher::start(file, move || ctx.request_repaint());
        Self {
            searcher,
            saved,
            text: String::new(),
            asked: String::new(),
            number: 0,
            answered: 0,
            shown: 0,
            seed: seed(),
            history: History::load(history),
            to_remember: None,
            listing: None,
            problems: Vec::new(),
            cleared: false,
            again: false,
            open: false,
            typing: None,
            recalled: None,
            suggested: Default::default(),
        }
    }

    /// For whatever writes to the library.
    pub fn changes(&self) -> Changes {
        self.searcher.changes()
    }

    /// The tags to suggest.
    pub fn vocabulary(&self) -> Arc<Vocabulary> {
        self.searcher.vocabulary()
    }

    #[cfg(test)]
    pub fn saved_menu(&self) -> &SavedMenu {
        &self.saved
    }

    /// What is in the box.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the grid has yet to be told the answer to what was last asked.
    pub fn waiting(&self) -> bool {
        let unanswered = !self.asked.is_empty() && self.answered != self.number;
        self.cleared || (unanswered && self.searcher.failed().is_none())
    }

    /// Whether the box has the keys.
    pub fn typing(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|memory| memory.has_focus(Id::unique(FIELD)))
    }

    /// Searches for `text`, afresh even if it is what was searched for, and
    /// remembers it as the latest.
    pub fn put(&mut self, ctx: &egui::Context, text: String) {
        self.replace(ctx, text);
        self.remember_later(Run::Whole);
    }

    /// Searches for a past search, which keeps its place among them.
    pub fn run_past(&mut self, ctx: &egui::Context, text: String) {
        self.replace(ctx, text);
        self.to_remember = None;
        self.history.picked();
    }

    /// The latest searches, the latest first.
    pub fn past(&self) -> impl Iterator<Item = &str> {
        self.history.latest()
    }

    /// Forgets the past searches, those the arrows go through too.
    pub fn forget_past(&mut self) {
        self.to_remember = None;
        self.history.clear();
    }

    fn replace(&mut self, ctx: &egui::Context, text: String) {
        // What was run before goes first.
        self.remember();
        self.again = true;
        self.history.reset();
        // Nothing is suggested until it is typed in.
        self.recalled = Some(text.clone());
        self.text = text;
        self.ask(ctx);
        ctx.request_repaint();
    }

    fn remember_later(&mut self, run: Run) {
        let text = self.text.trim();
        self.to_remember = (!text.is_empty()).then(|| (text.to_owned(), run));
    }

    /// Adds the search that was run to the past ones, once it has been answered
    /// and if nothing is wrong with it.
    fn remember(&mut self) {
        if self.answered != self.number {
            return;
        }
        let Some((text, run)) = self.to_remember.take() else {
            return;
        };
        if text != self.asked.trim() || !self.problems.is_empty() {
            return;
        }
        match run {
            Run::Whole => self.history.push(&text),
            Run::Tag { from } => self.history.push_step(&text, &from),
        }
    }

    /// Adds the tag `name` to the search, or leaves it out of the search.
    pub fn refine(&mut self, ctx: &egui::Context, name: &str, exclude: bool) {
        let known = self.known();
        let text = with_term(&self.text, name, exclude, &known);
        // Nothing to do if it was already asked for.
        if text != self.text {
            self.remember();
            // A tag clicked before the last one was answered carries on from
            // where that one did.
            let from = match self.to_remember.take() {
                Some((last, Run::Tag { from })) if last == self.text.trim() => from,
                _ => self.text.trim().to_owned(),
            };
            self.replace(ctx, text);
            self.remember_later(Run::Tag { from });
        }
    }

    /// Adds everything in `added` to the search at once, as one search among
    /// the past ones.
    pub fn refine_all(&mut self, ctx: &egui::Context, added: &str) {
        let known = self.known();
        let text = with_terms(&self.text, added, &known);
        if text != self.text {
            self.put(ctx, text);
        }
    }

    /// Says whether a lowercase word is a tag or an alias.
    fn known(&self) -> impl Fn(&str) -> bool + use<> {
        let vocabulary = self.searcher.vocabulary();
        move |word: &str| {
            let mut tags = vocabulary.tags.iter();
            tags.any(|tag| tag.name == word || tag.aliases.iter().any(|alias| alias == word))
        }
    }

    /// The files the grid can show.
    pub fn listing(&mut self, listing: Arc<Listing>) {
        self.searcher.listing(Arc::clone(&listing));
        self.listing = Some(listing);
    }

    /// What the grid should now show, if that changed.
    pub fn update(&mut self) -> Option<Change> {
        // Here and not where it was run, so that the sidebar's list does not
        // move under a click.
        self.remember();
        if std::mem::take(&mut self.cleared) {
            return Some(Change::All);
        }
        let found = self.searcher.take_found()?;
        // For an older text or list of files: the answer to the newer one is on
        // its way.
        let listing = self.listing.as_ref()?;
        if found.number != self.number || !Arc::ptr_eq(&found.listing, listing) {
            return None;
        }
        self.answered = found.number;
        let change = match found.results {
            Ok(results) => {
                self.problems.clear();
                let new = self.shown != found.number;
                self.shown = found.number;
                Some(Change::Found { results, new })
            }
            Err(problems) => {
                self.problems = problems;
                None
            }
        };
        self.remember();
        change
    }

    /// Draws the box and the buttons after it, across the room there is.
    /// `found` is how many are shown for a search, and whether searching again
    /// would show something else.
    pub fn show(&mut self, ui: &mut egui::Ui, found: Option<(usize, bool)>) {
        let id = Id::unique(FIELD);
        self.shortcuts(ui.ctx(), id);
        let narrow = ui.available_width() < NARROW;
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        let mut clear = false;
        // From the far end, so that the box has what the buttons leave.
        let field = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            self.sort_picker(ui, narrow);
            if let Some(saved) = self.saved.show(ui, self.text.trim()) {
                self.put(ui.ctx(), saved);
            }
            clear = self.clear_button(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.field(ui, id, found)
            })
            .inner
        });
        // Only now that the box has been drawn, so that what was typed in it is
        // remembered as on any other click out of it.
        if clear {
            self.replace(ui.ctx(), String::new());
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        self.note(ui, field.inner, found);
        self.ask(ui.ctx());
    }

    /// The button that empties the box, dimmed while there is nothing in it.
    /// Returns whether it was clicked.
    fn clear_button(&self, ui: &mut egui::Ui) -> bool {
        ui.add_enabled_ui(!self.text.is_empty(), |ui| {
            let button = IconButton {
                icon: Icon::Close,
                name: "Clear search",
                size: vec2(32.0, ui.spacing().interact_size.y),
                icon_size: 16.0,
                selected: false,
                frame: true,
            };
            button.show(ui).clicked()
        })
        .inner
    }

    /// `/` or Cmd or Ctrl+F gives the field the keys.
    fn shortcuts(&self, ctx: &egui::Context, id: Id) {
        // A `/` typed into a field is only a `/`.
        let typing = ctx.memory(|memory| memory.focused().is_some());
        let wanted = ctx.input_mut(|input| {
            let find = input.consume_key(Modifiers::COMMAND, Key::F)
                || input.consume_key(Modifiers::CTRL, Key::F);
            let slash = |event: &Event| matches!(event, Event::Text(text) if text == "/");
            let slashed = !typing && input.events.iter().any(slash);
            if slashed {
                input.events.retain(|event| !slash(event));
            }
            find || slashed
        });
        if wanted {
            ctx.memory_mut(|memory| memory.request_focus(id));
            cursor_to_end(ctx, id, &self.text);
        }
    }

    /// The text field and its suggestions, with the number of results at its
    /// right end. Returns where it is.
    fn field(&mut self, ui: &mut egui::Ui, id: Id, found: Option<(usize, bool)>) -> Rect {
        if !self.open && ui.memory(|memory| memory.has_focus(id)) {
            let (up, down) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::ArrowUp),
                    input.consume_key(Modifiers::NONE, Key::ArrowDown),
                )
            });
            let recalled = if up {
                self.history.older(&self.text)
            } else if down {
                self.history.newer()
            } else {
                None
            };
            if let Some(recalled) = recalled {
                self.text = recalled;
                self.recalled = Some(self.text.clone());
                cursor_to_end(ui.ctx(), id, &self.text);
            }
        }

        let width = ui.available_width();
        let count = self.count(found, width);
        let vocabulary = self.searcher.vocabulary();
        let (recalled, suggested) = (&self.recalled, &mut self.suggested);
        let magnifier = IdSalt::new("search magnifier");
        let dark = ui.visuals().dark_mode;
        let mut edit = egui::TextEdit::singleline(&mut self.text)
            .hint_text("Search tags and filters  ( / )")
            .prefix(egui::Atom::custom(magnifier, Vec2::splat(14.0)))
            .margin(Margin::symmetric(10, 4))
            .min_size(vec2(0.0, ui.spacing().interact_size.y))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(width);
        if let Some(count) = count {
            edit = edit.suffix(count);
        }
        let output = egui::CompletionPopup::new(id)
            .align(RectAlign::BOTTOM_START)
            .max_height(LIST_HEIGHT)
            .show(ui, edit, |query| {
                if recalled.as_deref() == Some(query.text) {
                    return Vec::new();
                }
                if suggested.0 != query.word || !Arc::ptr_eq(&suggested.1, &vocabulary) {
                    let found = suggest::for_search(&vocabulary, query.word);
                    *suggested = (
                        query.word.to_owned(),
                        Arc::clone(&vocabulary),
                        found
                            .into_iter()
                            .map(|found| suggest::line(found, dark))
                            .collect(),
                    );
                }
                suggested.2.clone()
            });
        self.open = output.is_open;
        if let Some(rect) = output.text_edit.response.rect(magnifier) {
            let colour = ui.visuals().weak_text_color();
            Icon::Search.paint(ui.painter(), rect, rect.width(), colour);
        }
        let response = &output.text_edit.response.response;

        if response.changed() || output.accepted.is_some() {
            self.history.reset();
            self.recalled = None;
        }
        if response.lost_focus() {
            // Enter and Esc are done with here, or the grid would open a
            // picture or drop its selection.
            let (enter, _) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::Enter),
                    input.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            // Searches again, for what changed since.
            self.again |= enter;
            self.remember_later(Run::Whole);
            ui.ctx().request_repaint();
        }

        let cursor = output.text_edit.cursor_range;
        self.typing = cursor.filter(|_| self.open).map(|cursor| {
            let end = byte_of(&self.text, cursor.primary.index.0);
            let start = self.text[..end]
                .rfind(char::is_whitespace)
                .map_or(0, |space| space + 1);
            start..end
        });
        let rect = response.rect;
        if !self.wrong().is_empty() {
            let stroke = Stroke::new(1.0, ui.visuals().error_fg_color);
            let corner = ui.visuals().widgets.inactive.corner_radius;
            ui.painter()
                .rect_stroke(rect, corner, stroke, StrokeKind::Inside);
        }
        rect
    }

    /// The direction of the order and then the picker, from right to left.
    fn sort_picker(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let term = order_terms(&self.text).pop();
        let typed = term.map(|term| self.text[term]["order:".len()..].to_lowercase());
        let typed = typed.as_deref().unwrap_or_default();
        let order = Order::parse(typed).ok();
        let chosen = match order {
            Some(order) => SORTS.iter().find(|(_, value)| sorts_by(value, order.by)),
            None => None,
        };

        let mut pick = None;
        let turnable = order.filter(|order| order.by != By::Random);
        let arrow = if turnable.is_some_and(|order| !order.descending) {
            Icon::Up
        } else {
            Icon::Down
        };
        let turn = ui.add_enabled_ui(turnable.is_some(), |ui| {
            let button = IconButton {
                icon: arrow,
                name: "Turn the order round",
                size: vec2(32.0, ui.spacing().interact_size.y),
                icon_size: 14.0,
                selected: false,
                frame: true,
            };
            button.show(ui)
        });
        if turn.inner.clicked()
            && let Some((order, (_, value))) = turnable.zip(chosen)
        {
            pick = Some(Some(turned(value, order)));
        }

        egui::ComboBox::from_id_salt("order")
            .width(if narrow { 80.0 } else { 110.0 })
            .height(LIST_HEIGHT)
            .wrap_mode(egui::TextWrapMode::Truncate)
            .selected_text(chosen.map_or(FOLDER_ORDER, |(label, _)| label))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(chosen.is_none(), FOLDER_ORDER)
                    .clicked()
                {
                    pick = Some(None);
                }
                for sort in &SORTS {
                    let selected = chosen == Some(sort);
                    if ui.selectable_label(selected, sort.0).clicked() {
                        // Picking random again shuffles again.
                        if sort.1 == "random" {
                            self.seed = seed();
                            self.again = true;
                        }
                        pick = Some(Some(sort.1.to_owned()));
                    }
                }
            });

        if let Some(value) = pick {
            self.text = with_order(&self.text, value.as_deref());
            self.recalled = Some(self.text.clone());
        }
    }

    /// What is wrong with the search. The word being typed is not wrong yet
    /// while it has suggestions.
    fn wrong(&self) -> Vec<&str> {
        if self.asked.trim().is_empty() {
            return Vec::new();
        }
        self.problems
            .iter()
            .filter(|problem| {
                self.typing.as_ref().is_none_or(|word| {
                    problem.span.end <= word.start || problem.span.start >= word.end
                })
            })
            .map(|problem| problem.message.as_str())
            .collect()
    }

    /// What the box, `width` wide, says at its right end.
    fn count(&self, found: Option<(usize, bool)>, width: f32) -> Option<String> {
        if self.searcher.failed().is_some()
            || self.asked.trim().is_empty()
            || !self.wrong().is_empty()
        {
            return None;
        }
        let Some((count, stale)) = found else {
            return (self.answered != self.number).then(|| "Searching…".to_owned());
        };
        let mut text = match count {
            count if width < SHORT => grouped(count),
            1 => "1 result".to_owned(),
            count => format!("{} results", grouped(count)),
        };
        if stale && width >= LONG {
            text += ", Enter to search again";
        }
        Some(text)
    }

    /// Says under the box what is wrong, over the grid so that nothing moves.
    fn note(&self, ui: &egui::Ui, field: Rect, found: Option<(usize, bool)>) {
        let error = self.searcher.failed();
        let wrong: Vec<&str> = error
            .as_deref()
            .map_or_else(|| self.wrong(), |error| vec![error]);
        let stale = found.is_some_and(|(_, stale)| stale) && field.width() < LONG;
        let (lines, colour) = if !wrong.is_empty() {
            (wrong, ui.visuals().error_fg_color)
        } else if stale && !self.asked.trim().is_empty() {
            (
                vec!["Enter to search again"],
                ui.visuals().weak_text_color(),
            )
        } else {
            return;
        };
        let room = ui.ctx().content_rect().width() - field.left() - 24.0;
        egui::Area::new(Id::unique("search note"))
            .fixed_pos(field.left_bottom() + vec2(0.0, 8.0))
            .interactable(false)
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(field.width().max(280.0).min(room));
                    for line in lines {
                        ui.add(egui::Label::new(egui::RichText::new(line).color(colour)).wrap());
                    }
                });
            });
    }

    /// Asks for a new search if the text changed.
    fn ask(&mut self, ctx: &egui::Context) {
        let again = std::mem::take(&mut self.again);
        if !again && self.text.trim() == self.asked.trim() {
            return;
        }
        if self.text.trim().is_empty() {
            if !self.asked.is_empty() {
                self.searcher.search(None);
                // Whatever is still on its way is not wanted.
                self.number += 1;
                self.problems.clear();
                self.cleared = true;
                self.asked.clear();
                ctx.request_repaint();
            }
            return;
        }
        self.number += 1;
        self.asked.clone_from(&self.text);
        self.searcher.search(Some(Query {
            number: self.number,
            text: self.text.clone(),
            seed: self.seed,
        }));
    }
}

/// A number to shuffle by.
fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// Puts the cursor of the box `id` after `text`.
pub fn cursor_to_end(ctx: &egui::Context, id: Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    let end = CCursor::new(CharIndex(text.chars().count()));
    state.cursor.set_char_range(Some(CCursorRange::one(end)));
    state.store(ctx, id);
}

/// Where the character numbered `index` starts.
fn byte_of(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn sorts_by(value: &str, by: By) -> bool {
    Order::parse(value).is_ok_and(|order| order.by == by)
}

/// What follows `order:` to turn `order` round.
fn turned(value: &str, order: Order) -> String {
    match (value, order.by, order.descending) {
        (_, By::Shape, true) => "portrait".to_owned(),
        (_, By::Shape, false) => "landscape".to_owned(),
        (_, _, true) => format!("{value}_asc"),
        (_, _, false) => format!("{value}_desc"),
    }
}

/// `text` with its `order:` replaced by this one, or taken out.
fn with_order(text: &str, order: Option<&str>) -> String {
    let mut text = text.to_owned();
    for term in order_terms(&text).into_iter().rev() {
        let start = text[..term.start].trim_end().len();
        text.replace_range(start..term.end, "");
    }
    let mut text = text.trim().to_owned();
    if let Some(order) = order {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str("order:");
        text.push_str(order);
    }
    text
}

#[cfg(test)]
mod tests;
