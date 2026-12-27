//! The window for managing tags: all of them with their counts, and for the one
//! chosen its name, category, aliases and implied tags.

use std::sync::Arc;

use eframe::egui::{self, Id, Key, Modifiers, RectAlign, RichText};

use crate::library::{Category, Tag, TagId};
use crate::search::{Vocabulary, Word};
use crate::suggest::colour;

use super::change::CATEGORIES;
use super::panel::suggestions;
use super::rules::{Details, Look, TagChange};
use super::worker::{Request, Worker};

const SIZE: [f32; 2] = [640.0, 560.0];
/// Where it first opens: clear of the bars above the grid.
const PLACE: [f32; 2] = [40.0, 72.0];
const LIST_WIDTH: f32 = 250.0;
/// The most height of a list of suggestions.
const SUGGESTED_HEIGHT: f32 = 240.0;

/// What is waiting to be confirmed.
enum Confirm {
    Merge(String),
    Delete,
}

/// What is typed about the chosen tag.
#[derive(Default)]
struct Form {
    /// The tag it was typed about, and its name then.
    about: Option<(TagId, String)>,
    rename: String,
    keep_alias: bool,
    merge: String,
    alias: String,
    implies: String,
    confirm: Option<Confirm>,
}

impl Form {
    /// Starts afresh for another tag, or for the same one under another name.
    fn about(&mut self, tag: &Tag) {
        let about = Some((tag.id, tag.name.clone()));
        if self.about != about {
            *self = Self {
                about,
                rename: tag.name.clone(),
                keep_alias: true,
                ..Self::default()
            };
        }
    }
}

/// The lines of the list, and what they were picked by.
#[derive(Default)]
struct Rows {
    filter: String,
    vocabulary: Arc<Vocabulary>,
    /// Places in the vocabulary.
    shown: Vec<usize>,
}

#[derive(Default)]
pub struct Manager {
    pub open: bool,
    filter: String,
    rows: Rows,
    chosen: Option<Look>,
    /// What was last asked about, with the tags as they were then.
    asked: Option<(Look, Arc<Vocabulary>)>,
    /// Of the latest question to the worker.
    number: u64,
    details: Option<Arc<Details>>,
    form: Form,
    /// Whether a text box of the window had the keyboard in the last frame.
    pub typing: bool,
    /// A suggestion was picked with the arrows, so Enter takes it.
    picking: bool,
}

impl Manager {
    /// While a change waits to be confirmed, Esc takes the question back and
    /// Enter does nothing, whatever is behind it. Returns whether one does.
    /// Call before anything else reads the keys.
    pub fn confirming(&mut self, ctx: &egui::Context) -> bool {
        if !self.open || self.form.confirm.is_none() {
            return false;
        }
        let escape = ctx.input_mut(|input| {
            input.consume_key(Modifiers::NONE, Key::Enter);
            input.consume_key(Modifiers::NONE, Key::Escape)
        });
        if escape {
            self.form.confirm = None;
        }
        true
    }

    /// Draws the window, if it is open. `message` is the last thing done, or
    /// why it could not be.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        worker: &Worker,
        vocabulary: &Arc<Vocabulary>,
        message: &mut String,
    ) {
        if !self.open {
            self.typing = false;
            // Read again when next shown.
            self.asked = None;
            return;
        }
        let (undoes, redoes) = {
            let mut news = worker.news();
            if let Some(tag) = news.show.take() {
                self.chosen = Some(Look::Numbered(tag));
            }
            // Taken, so that an answer about the tag chosen before cannot
            // override a click made since.
            if let Some((number, details)) = news.tag.take()
                && number == self.number
            {
                // By number from now on, which a new name does not change.
                // Not if another tag has been clicked since this was asked.
                if let Some(details) = &details
                    && let Some((asked, _)) = &mut self.asked
                    && self.chosen.as_ref() == Some(asked)
                {
                    *asked = Look::Numbered(details.tag.id);
                    self.chosen = Some(asked.clone());
                }
                self.details = details;
            }
            if let Some(error) = news.error.take() {
                *message = error;
            }
            (news.undoes.clone(), news.redoes.clone())
        };
        if let Some(chosen) = &self.chosen {
            let current = self
                .asked
                .as_ref()
                .is_some_and(|(look, with)| look == chosen && Arc::ptr_eq(with, vocabulary));
            if !current {
                self.asked = Some((chosen.clone(), Arc::clone(vocabulary)));
                self.number += 1;
                worker.ask(Request::Look(self.number, chosen.clone()));
            }
        }

        let mut open = true;
        let mut typing = false;
        egui::Window::new("Manage tags")
            .open(&mut open)
            .default_size(SIZE)
            .default_pos(PLACE)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let filter = egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter tags")
                        .desired_width(LIST_WIDTH - 8.0);
                    typing |= ui.add(filter).has_focus();
                    let undo = ui.add_enabled(undoes.is_some(), egui::Button::new("Undo"));
                    if let Some(what) = &undoes
                        && undo.on_hover_text(format!("{what} (Cmd/Ctrl+Z)")).clicked()
                    {
                        worker.ask(Request::Undo);
                    }
                    let redo = ui.add_enabled(redoes.is_some(), egui::Button::new("Redo"));
                    if let Some(what) = &redoes
                        && redo
                            .on_hover_text(format!("{what} (Cmd/Ctrl+Shift+Z)"))
                            .clicked()
                    {
                        worker.ask(Request::Redo);
                    }
                });
                if !message.is_empty() {
                    ui.add(egui::Label::new(RichText::new(message.as_str()).weak()).wrap());
                }
                ui.separator();
                let height = ui.available_height();
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(LIST_WIDTH, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_size(egui::vec2(LIST_WIDTH, height));
                            self.list(ui, vocabulary);
                        },
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("tag details")
                            .auto_shrink(false)
                            .max_height(height)
                            .show(ui, |ui| {
                                typing |= self.details(ui, worker, vocabulary);
                            });
                    });
                });
            });
        self.open = open;
        self.typing = open && typing;
    }

    /// Every tag that fits the filter, the most used first.
    fn list(&mut self, ui: &mut egui::Ui, vocabulary: &Arc<Vocabulary>) {
        let filter = self.filter.trim().to_lowercase().replace(' ', "_");
        if self.rows.filter != filter || !Arc::ptr_eq(&self.rows.vocabulary, vocabulary) {
            self.rows = Rows {
                shown: fitting(vocabulary, &filter),
                filter,
                vocabulary: Arc::clone(vocabulary),
            };
        }
        let rows = &self.rows;
        if rows.shown.is_empty() {
            ui.weak(if vocabulary.tags.is_empty() {
                "No tags yet."
            } else {
                "No tag fits."
            });
            return;
        }
        // The chosen tag's name, to mark it by.
        let chosen = self.details.as_ref().map(|details| &details.tag.name);
        let mut picked = None;
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("tag list")
            .auto_shrink(false)
            .show_rows(ui, height, rows.shown.len(), |ui, visible| {
                for &place in &rows.shown[visible] {
                    let word = &vocabulary.tags[place];
                    let text = RichText::new(label(word, &rows.filter))
                        .color(colour(word.category, ui.visuals().dark_mode));
                    let button = egui::Button::selectable(chosen == Some(&word.name), text)
                        .right_text(word.count.to_string())
                        .truncate()
                        .min_size(egui::vec2(ui.available_width(), height));
                    if ui.add(button).clicked() {
                        picked = Some(word.name.clone());
                    }
                }
            });
        if let Some(name) = picked {
            self.chosen = Some(Look::Named(name));
        }
    }

    /// The chosen tag and what can be done to it. Returns whether a text box
    /// has the keyboard.
    fn details(
        &mut self,
        ui: &mut egui::Ui,
        worker: &Worker,
        vocabulary: &Arc<Vocabulary>,
    ) -> bool {
        let Some(details) = self.details.clone() else {
            ui.weak("Choose a tag to rename, merge or delete it, or to give it aliases and implied tags.");
            return false;
        };
        let tag = &details.tag;
        self.form.about(tag);
        let mut typing = false;
        let mut change = None;
        let dark = ui.visuals().dark_mode;

        let name = RichText::new(&tag.name)
            .strong()
            .size(18.0)
            .color(colour(tag.category, dark));
        ui.add(egui::Label::new(name).wrap());
        let found = vocabulary
            .tags
            .iter()
            .find(|word| word.name == tag.name)
            .map_or(0, |word| word.count);
        let given = details.given;
        ui.weak(counts(given, found));

        ui.horizontal(|ui| {
            ui.label("Category");
            let mut category = tag.category;
            egui::ComboBox::from_id_salt("category")
                .selected_text(title(category))
                .show_ui(ui, |ui| {
                    for each in CATEGORIES {
                        ui.selectable_value(&mut category, each, title(each));
                    }
                });
            if category != tag.category {
                change = Some(TagChange::SetCategory {
                    tag: tag.id,
                    category,
                });
            }
        });

        ui.separator();
        ui.label("Name");
        let entry = Entry {
            id: "rename tag",
            hint: "New name",
            button: "Rename",
            suggest: None,
        };
        if let Some(to) = entry.show(ui, &mut self.form.rename, &mut self.picking, &mut typing)
            && to.trim() != tag.name
        {
            change = Some(TagChange::Rename {
                tag: tag.id,
                to,
                keep_alias: self.form.keep_alias,
            });
        }
        ui.checkbox(&mut self.form.keep_alias, "Keep the old name as an alias");

        ui.separator();
        ui.label("Aliases");
        ui.weak("Other names that find or add this tag.");
        ui.horizontal_wrapped(|ui| {
            for alias in &details.aliases {
                if ui
                    .button(format!("{alias} ×"))
                    .on_hover_text("Remove this alias")
                    .clicked()
                {
                    change = Some(TagChange::RemoveAlias {
                        tag: tag.id,
                        name: alias.clone(),
                    });
                }
            }
        });
        let entry = Entry {
            id: "add alias",
            hint: "Another name",
            button: "Add alias",
            suggest: None,
        };
        if let Some(name) = entry.show(ui, &mut self.form.alias, &mut self.picking, &mut typing) {
            change = Some(TagChange::AddAlias { tag: tag.id, name });
            self.form.alias.clear();
        }

        ui.separator();
        ui.label("Implies");
        ui.weak("Pictures with this tag also count as these, as a character does their series.");
        for other in &details.implies {
            if implication(ui, other, &mut self.chosen) {
                change = Some(TagChange::Unimply {
                    tag: tag.id,
                    implies: other.id,
                });
            }
        }
        let entry = Entry {
            id: "add implication",
            hint: "Tag, or series:name for a new one",
            button: "Add",
            suggest: Some(vocabulary),
        };
        if let Some(implies) =
            entry.show(ui, &mut self.form.implies, &mut self.picking, &mut typing)
        {
            change = Some(TagChange::Imply {
                tag: tag.id,
                implies,
            });
            self.form.implies.clear();
        }
        if !details.implied_by.is_empty() {
            ui.label("Implied by");
            for other in &details.implied_by {
                if implication(ui, other, &mut self.chosen) {
                    change = Some(TagChange::Unimply {
                        tag: other.id,
                        implies: tag.id,
                    });
                }
            }
        }

        ui.separator();
        ui.label("Merge into");
        ui.weak("Its pictures move to the other tag, and its name becomes an alias of that one.");
        let entry = Entry {
            id: "merge tag",
            hint: "The tag to keep",
            button: "Merge…",
            suggest: Some(vocabulary),
        };
        if let Some(into) = entry.show(ui, &mut self.form.merge, &mut self.picking, &mut typing) {
            self.form.confirm = Some(Confirm::Merge(into.trim().to_owned()));
        }

        ui.separator();
        if ui.button("Delete tag…").clicked() {
            self.form.confirm = Some(Confirm::Delete);
        }

        if let Some(confirm) = &self.form.confirm {
            let (question, yes, confirmed) = match confirm {
                Confirm::Merge(into) => (
                    format!("Merge {} into {into}?", tag.name),
                    "Merge",
                    TagChange::Merge {
                        tag: tag.id,
                        into: into.clone(),
                    },
                ),
                Confirm::Delete => (
                    format!("Delete {} from {}?", tag.name, pictures(given)),
                    "Delete",
                    TagChange::Delete(tag.id),
                ),
            };
            let mut answered = false;
            egui::Modal::new(Id::unique("confirm tag change")).show(ui.ctx(), |ui| {
                ui.label(question);
                ui.horizontal(|ui| {
                    if ui.button(yes).clicked() {
                        change = Some(confirmed);
                        answered = true;
                    }
                    answered |= ui.button("Cancel").clicked();
                });
            });
            if answered {
                self.form.confirm = None;
            }
        }

        if let Some(change) = change {
            worker.ask(Request::Manage(change));
        }
        typing
    }
}

fn pictures(count: usize) -> String {
    match count {
        1 => "1 picture".to_owned(),
        count => format!("{count} pictures"),
    }
}

/// How many pictures were `given` a tag, and how many a search for it `found`,
/// which also counts those with a tag that implies it.
fn counts(given: usize, found: u32) -> String {
    let on = format!("On {}.", pictures(given));
    if given == found as usize {
        on
    } else {
        format!("{on} A search finds {found}, with the tags that imply it.")
    }
}

/// The tags whose names or aliases hold `filter`, as places in the vocabulary.
fn fitting(vocabulary: &Vocabulary, filter: &str) -> Vec<usize> {
    let fits = |word: &Word| {
        word.name.contains(filter) || word.aliases.iter().any(|alias| alias.contains(filter))
    };
    let tags = vocabulary.tags.iter().enumerate();
    tags.filter(|(_, word)| fits(word))
        .map(|(place, _)| place)
        .collect()
}

/// How a tag is listed: with the alias that the filter found it by, if not by
/// its name.
fn label(word: &Word, filter: &str) -> String {
    if !word.name.contains(filter)
        && let Some(alias) = word.aliases.iter().find(|alias| alias.contains(filter))
    {
        return format!("{alias} → {}", word.name);
    }
    word.name.clone()
}

fn title(category: Category) -> &'static str {
    match category {
        Category::Artist => "Artist",
        Category::Series => "Series",
        Category::Character => "Character",
        Category::General => "General",
        Category::Meta => "Meta",
    }
}

/// One end of an implication: the other tag, which can be gone to. Returns
/// whether to remove the implication.
fn implication(ui: &mut egui::Ui, other: &Tag, chosen: &mut Option<Look>) -> bool {
    ui.horizontal(|ui| {
        let remove = ui.small_button("×").on_hover_text("Remove").clicked();
        let name = RichText::new(&other.name).color(colour(other.category, ui.visuals().dark_mode));
        if ui
            .add(egui::Button::new(name).frame(false).truncate())
            .clicked()
        {
            *chosen = Some(Look::Numbered(other.id));
        }
        remove
    })
    .inner
}

/// A text box with a button, for one tag name.
struct Entry<'a> {
    id: &'static str,
    hint: &'static str,
    button: &'static str,
    /// The tags to suggest.
    suggest: Option<&'a Arc<Vocabulary>>,
}

impl Entry<'_> {
    /// What was typed, once Enter or the button is pressed.
    fn show(
        self,
        ui: &mut egui::Ui,
        text: &mut String,
        picking: &mut bool,
        typing: &mut bool,
    ) -> Option<String> {
        let id = Id::unique(self.id);
        let mut pressed = false;
        let response = ui
            .horizontal(|ui| {
                let width = (ui.available_width() - 90.0).clamp(80.0, 240.0);
                let edit = egui::TextEdit::singleline(text)
                    .id(id)
                    .hint_text(self.hint)
                    .desired_width(width);
                let response = match self.suggest {
                    None => ui.add(edit),
                    Some(vocabulary) => {
                        if ui.memory(|memory| memory.has_focus(id)) {
                            *picking |= ui.input(|input| {
                                input.key_pressed(Key::ArrowUp) || input.key_pressed(Key::ArrowDown)
                            });
                        }
                        // Enter takes a suggestion only once the arrows have
                        // picked one: a new name may be the start of another.
                        let take = if *picking {
                            vec![Key::Tab, Key::Enter]
                        } else {
                            vec![Key::Tab]
                        };
                        let dark = ui.visuals().dark_mode;
                        let output = egui::CompletionPopup::new(id)
                            .align(RectAlign::BOTTOM_START)
                            .max_height(SUGGESTED_HEIGHT)
                            .accept_keys(take)
                            .show(ui, edit, |query| suggestions(vocabulary, query.word, dark));
                        let response = output.text_edit.response.response;
                        if response.changed() || output.accepted.is_some() {
                            *picking = false;
                        }
                        response
                    }
                };
                let button = egui::Button::new(self.button);
                pressed = ui.add_enabled(!text.trim().is_empty(), button).clicked();
                response
            })
            .inner;
        // Enter is done with here, or the grid would open a picture.
        let entered = response.lost_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        *typing |= entered || response.has_focus();
        ((entered || pressed) && !text.trim().is_empty()).then(|| text.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_finds_tags_by_name_or_alias() {
        let word = |name: &str, aliases: &[&str]| Word {
            name: name.to_owned(),
            category: Category::General,
            count: 1,
            aliases: aliases.iter().map(|&alias| alias.to_owned()).collect(),
        };
        let vocabulary = Vocabulary {
            tags: vec![word("rabbit_ears", &["bunny_ears"]), word("hat", &[])],
        };
        assert_eq!(fitting(&vocabulary, ""), [0, 1]);
        assert_eq!(fitting(&vocabulary, "ha"), [1]);
        assert_eq!(fitting(&vocabulary, "bunny"), [0]);
        assert_eq!(
            label(&vocabulary.tags[0], "bunny"),
            "bunny_ears → rabbit_ears"
        );
        assert_eq!(label(&vocabulary.tags[0], "ears"), "rabbit_ears");
    }
}
