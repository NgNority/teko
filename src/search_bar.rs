//! The row above the grid: what is searched for, with suggestions while typing,
//! the saved searches, the order, and how many were found or what is wrong.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::text::{CCursor, CCursorRange, CharIndex};
use eframe::egui::{self, Event, Id, Key, Modifiers, RectAlign};

use crate::history::History;
use crate::indexer::Listing;
use crate::saved_menu::SavedMenu;
use crate::search::{By, Order, Problem, Vocabulary, order_terms, with_term};
use crate::searcher::{Changes, Query, Results, Searcher};
use crate::suggest;

/// The text field, so that it can be given the keys.
const FIELD: &str = "search";
/// What the row needs beside the text field.
const CONTROLS: f32 = 476.0;
/// The most height of the list of suggestions.
const LIST_HEIGHT: f32 = 340.0;
/// What the sort picker offers, by name and by what follows `order:`.
const SORTS: [(&str, &str); 12] = [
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
        let vocabulary = self.searcher.vocabulary();
        let known = |word: &str| {
            let mut tags = vocabulary.tags.iter();
            tags.any(|tag| tag.name == word || tag.aliases.iter().any(|alias| alias == word))
        };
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

    /// Draws the row. `found` is how many are shown for a search, and whether
    /// searching again would show something else.
    pub fn show(&mut self, ui: &mut egui::Ui, found: Option<(usize, bool)>) {
        let id = Id::unique(FIELD);
        self.shortcuts(ui.ctx(), id);
        ui.horizontal(|ui| {
            let cursor = self.field(ui, id);
            if let Some(saved) = self.saved.show(ui, self.text.trim()) {
                self.put(ui.ctx(), saved);
            }
            self.sort_picker(ui);
            self.status(ui, found, cursor);
        });
        self.ask(ui.ctx());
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

    /// The text field and its suggestions. Returns the word being typed, as
    /// bytes of the text, while suggestions are shown for it.
    fn field(&mut self, ui: &mut egui::Ui, id: Id) -> Option<Range<usize>> {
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

        let vocabulary = self.searcher.vocabulary();
        let (recalled, suggested) = (&self.recalled, &mut self.suggested);
        let width = (ui.available_width() - CONTROLS).max(160.0);
        let dark = ui.visuals().dark_mode;
        let edit = egui::TextEdit::singleline(&mut self.text)
            .hint_text("Search tags and filters  ( / )")
            .desired_width(width);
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

        let cursor = output.text_edit.cursor_range?.primary.index.0;
        let end = byte_of(&self.text, cursor);
        let start = self.text[..end]
            .rfind(char::is_whitespace)
            .map_or(0, |space| space + 1);
        self.open.then_some(start..end)
    }

    fn sort_picker(&mut self, ui: &mut egui::Ui) {
        let term = order_terms(&self.text).pop();
        let typed = term.map(|term| self.text[term]["order:".len()..].to_lowercase());
        let typed = typed.as_deref().unwrap_or_default();
        let order = Order::parse(typed).ok();
        let chosen = match order {
            Some(order) => SORTS.iter().find(|(_, value)| sorts_by(value, order.by)),
            None => None,
        };

        let mut pick = None;
        egui::ComboBox::from_id_salt("order")
            .width(110.0)
            .height(LIST_HEIGHT)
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

        let turnable = order.filter(|order| order.by != By::Random);
        let arrow = if turnable.is_some_and(|order| !order.descending) {
            "⬆"
        } else {
            "⬇"
        };
        let turn = ui
            .add_enabled(turnable.is_some(), egui::Button::new(arrow))
            .on_hover_text("Turn the order round");
        if turn.clicked()
            && let Some((order, (_, value))) = turnable.zip(chosen)
        {
            pick = Some(Some(turned(value, order)));
        }

        if let Some(value) = pick {
            self.text = with_order(&self.text, value.as_deref());
            self.recalled = Some(self.text.clone());
        }
    }

    /// How many were found, or what is wrong.
    fn status(
        &self,
        ui: &mut egui::Ui,
        found: Option<(usize, bool)>,
        typing: Option<Range<usize>>,
    ) {
        if let Some(error) = self.searcher.failed() {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        if self.asked.trim().is_empty() {
            return;
        }
        // The word being typed is not wrong yet while it has suggestions.
        let wrong: Vec<&str> = self
            .problems
            .iter()
            .filter(|problem| {
                typing.as_ref().is_none_or(|word| {
                    problem.span.end <= word.start || problem.span.start >= word.end
                })
            })
            .map(|problem| problem.message.as_str())
            .collect();
        if let Some(first) = wrong.first() {
            let text = egui::RichText::new(*first).color(ui.visuals().error_fg_color);
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(wrong.join("\n"));
        } else if let Some((count, stale)) = found {
            ui.label(match count {
                1 => "1 result".to_owned(),
                count => format!("{count} results"),
            });
            if stale {
                ui.weak("Enter to search again");
            }
        } else if self.answered != self.number {
            ui.weak("Searching…");
        }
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

fn cursor_to_end(ctx: &egui::Context, id: Id, text: &str) {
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
