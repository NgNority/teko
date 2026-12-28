//! The window for managing tags: all of them with their counts, and for the one
//! chosen its name, category, aliases and implied tags.

use std::sync::Arc;

use eframe::egui::{
    self, Id, Key, Margin, Modifiers, Rect, RectAlign, RichText, UiBuilder, pos2, vec2,
};

use crate::dialog::{self, Dialog};
use crate::icons::Icon;
use crate::library::{Category, DeletedTag, MergedName, Tag, TagId};
use crate::search::{Vocabulary, Word};
use crate::suggest::colour;

use super::change::CATEGORIES;
use super::deleted_list;
use super::merged_list::{self, Asked, Merging};
use super::panel::{history_button, history_key, suggestions};
use super::rules::{Details, Look, TagChange};
use super::worker::{Request, Worker};

/// The size of the window, where the app's window has room for it.
const SIZE: egui::Vec2 = vec2(760.0, 500.0);
/// The width of the list of tags, and the share of a narrow window it gets.
const LIST_WIDTH: f32 = 250.0;
const LIST_SHARE: f32 = 0.4;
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

/// What the right side of the window shows.
#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    #[default]
    Tag,
    Deleted,
    Merged,
}

#[derive(Default)]
pub struct Manager {
    open: bool,
    filter: String,
    /// A tag that the list is still to scroll to.
    reveal: Option<String>,
    rows: Rows,
    chosen: Option<Look>,
    /// What was last asked about, with the tags as they were then.
    asked: Option<(Look, Arc<Vocabulary>)>,
    /// Of the latest question to the worker.
    number: u64,
    details: Option<Arc<Details>>,
    view: View,
    deleted: Arc<Vec<DeletedTag>>,
    merged: Arc<Vec<MergedName>>,
    merging: Merging,
    /// The tags as they were when the deleted and merged ones were last asked
    /// for.
    listed: Option<Arc<Vocabulary>>,
    form: Form,
    /// Whether a text box of the window had the keyboard in the last frame.
    typing: bool,
    suggestions: Suggesting,
}

/// Where the list of suggestions under a text box is at.
#[derive(Default)]
pub(super) struct Suggesting {
    /// It is open, and Esc is its to close.
    open: bool,
    /// One was picked with the arrows, so Enter takes it.
    picking: bool,
}

impl Manager {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the window, with the tag named `tag` chosen if one is given, and
    /// else the one that was.
    pub fn open(&mut self, ctx: &egui::Context, worker: &Worker, tag: Option<String>) {
        if let Some(name) = tag {
            // So that the list can show it.
            self.filter.clear();
            self.reveal = Some(name.clone());
            self.chosen = Some(Look::Named(name));
            self.view = View::Tag;
            // Left by a change made before, and not to override this.
            worker.news().show = None;
        }
        self.open = true;
        dialog::take_over(ctx);
    }

    /// The keys that are not for a text box or a list of suggestions.
    fn keys(&mut self, ctx: &egui::Context, worker: &Worker) {
        // While a change waits to be confirmed, Esc takes the question back and
        // Enter does nothing.
        if self.form.confirm.is_some() || self.merging.confirm.is_some() {
            let escape = ctx.input_mut(|input| {
                input.consume_key(Modifiers::NONE, Key::Enter);
                input.consume_key(Modifiers::NONE, Key::Escape)
            });
            if escape {
                self.form.confirm = None;
                self.merging.confirm = None;
            }
        } else if self.typing {
            // Outside a list of suggestions, Esc has already taken the box's
            // focus away. It should do no more.
            if !self.suggestions.open {
                ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            }
        } else if ctx.memory(|memory| memory.focused().is_none()) {
            let asked: Vec<Request> = ctx.input(|input| {
                let events = input.events.iter();
                events.filter_map(history_key).collect()
            });
            for request in asked {
                worker.ask(request);
            }
        }
    }

    /// Draws the window, if it is open, and takes every key while it is, so
    /// call this before anything else reads them. `message` is the last thing
    /// done, or why it could not be.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        worker: &Worker,
        vocabulary: &Arc<Vocabulary>,
        message: &mut String,
    ) {
        if !self.open {
            self.typing = false;
            self.suggestions.open = false;
            // Read again when next shown.
            self.asked = None;
            self.listed = None;
            self.merging = Merging::default();
            return;
        }
        self.keys(ctx, worker);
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
            if let Some(deleted) = news.deleted.take() {
                self.deleted = deleted;
            }
            if let Some(merged) = news.merged.take() {
                self.merged = merged;
            }
            if let Some(preview) = news.preview.take()
                && self.merging.asked.as_deref() == Some(&preview.name)
            {
                self.merging.asked = None;
                self.merging.confirm = Some(merged_list::Confirm::Remove(preview));
            }
            if let Some(error) = news.error.take() {
                *message = error;
            }
            (news.undoes.clone(), news.redoes.clone())
        };
        let current = self.listed.as_ref();
        if !current.is_some_and(|with| Arc::ptr_eq(with, vocabulary)) {
            self.listed = Some(Arc::clone(vocabulary));
            worker.ask(Request::ListDeleted);
            worker.ask(Request::ListMerged);
        }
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

        let window = Dialog {
            id: "manage tags",
            title: "Manage tags",
            close: "Close manage tags (Esc)",
            size: SIZE,
        };
        let mut typing = false;
        self.suggestions.open = false;
        let close = window.show(
            ctx,
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if history_button(ui, Icon::Redo, "Redo", redoes, "Cmd/Ctrl+Shift+Z") {
                    worker.ask(Request::Redo);
                }
                if history_button(ui, Icon::Undo, "Undo", undoes, "Cmd/Ctrl+Z") {
                    worker.ask(Request::Undo);
                }
            },
            |ui, body| {
                let width = LIST_WIDTH.min(body.width() * LIST_SHARE);
                let line = ui.visuals().widgets.noninteractive.bg_stroke;
                let divide = body.left() + width;
                ui.painter().vline(divide, body.y_range(), line);

                let left = Rect::from_min_max(body.min, pos2(divide, body.bottom()));
                ui.scope_builder(UiBuilder::new().max_rect(left.shrink(10.0)), |ui| {
                    let filter = egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter tags")
                        .desired_width(f32::INFINITY);
                    typing |= ui.add(filter).has_focus();
                    let frame = egui::Frame::new().inner_margin(Margin {
                        top: 8,
                        ..Margin::ZERO
                    });
                    egui::Panel::bottom("show deleted and merged tags")
                        .resizable(false)
                        .frame(frame)
                        .show(ui, |ui| {
                            let deleted = self.deleted.len();
                            self.view_row(ui, View::Deleted, "Deleted tags", deleted);
                            let merged = self.merged.len();
                            self.view_row(ui, View::Merged, "Merged tags", merged);
                        });
                    self.list(ui, vocabulary);
                });
                let right = Rect::from_min_max(pos2(divide + 1.0, body.top() + 1.0), body.max);
                ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
                    ui.shrink_clip_rect(right);
                    if !message.is_empty() {
                        footer(ui, message);
                    }
                    if self.view == View::Merged {
                        egui::Frame::new()
                            .inner_margin(Margin::symmetric(18, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let view = merged_list::View {
                                    merged: &self.merged,
                                    filter: &self.rows.filter,
                                    vocabulary,
                                    suggesting: &mut self.suggestions,
                                    typing: &mut typing,
                                    message,
                                };
                                match merged_list::show(ui, &mut self.merging, view) {
                                    Some(Asked::Change(change)) => {
                                        worker.ask(Request::Manage(change));
                                    }
                                    Some(Asked::Preview(name)) => {
                                        self.merging.asked = Some(name.clone());
                                        worker.ask(Request::PreviewRemoval(name));
                                    }
                                    None => {}
                                }
                            });
                        return;
                    }
                    if self.view == View::Deleted {
                        egui::Frame::new()
                            .inner_margin(Margin::symmetric(18, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let filter = &self.rows.filter;
                                if let Some(name) = deleted_list::show(ui, &self.deleted, filter) {
                                    worker.ask(Request::Manage(TagChange::Restore(name)));
                                }
                            });
                        return;
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("tag details")
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(Margin::symmetric(18, 12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    typing |= self.details(ui, worker, vocabulary);
                                });
                        });
                });
            },
        );
        if close {
            self.open = false;
            self.reveal = None;
            self.form.confirm = None;
            self.merging.confirm = None;
            ctx.request_repaint();
        }
        self.typing = self.open && typing;
        dialog::swallow_keys(ctx);
    }

    /// A line under the list that shows the deleted or the merged tags.
    fn view_row(&mut self, ui: &mut egui::Ui, view: View, name: &str, count: usize) {
        let button = egui::Button::selectable(self.view == view, name)
            .right_text(count.to_string())
            .min_size(vec2(ui.available_width(), ui.spacing().interact_size.y));
        if ui.add(button).clicked() {
            self.view = view;
            self.form.confirm = None;
            self.merging.confirm = None;
            self.merging.asked = None;
        }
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
        let chosen = chosen.filter(|_| self.view == View::Tag);
        let mut picked = None;
        let height = ui.spacing().interact_size.y;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("tag list")
            .auto_shrink(false);
        // Not while the window is only being measured.
        if !ui.is_sizing_pass()
            && let Some(name) = &self.reveal
            && let Some(row) = rows
                .shown
                .iter()
                .position(|&place| vocabulary.tags[place].name == *name)
        {
            // In the middle of what is seen.
            let step = height + ui.spacing().item_spacing.y;
            let above = (ui.available_height() - height) / 2.0;
            area = area.vertical_scroll_offset((row as f32 * step - above).max(0.0));
            self.reveal = None;
        }
        area.show_rows(ui, height, rows.shown.len(), |ui, visible| {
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
            self.reveal = None;
            self.view = View::Tag;
            self.merging.confirm = None;
            self.merging.asked = None;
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
        if let Some(to) = entry.show(
            ui,
            &mut self.form.rename,
            &mut self.suggestions,
            &mut typing,
        ) && to.trim() != tag.name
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
        if let Some(name) = entry.show(ui, &mut self.form.alias, &mut self.suggestions, &mut typing)
        {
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
        if let Some(implies) = entry.show(
            ui,
            &mut self.form.implies,
            &mut self.suggestions,
            &mut typing,
        ) {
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
        if let Some(into) = entry.show(ui, &mut self.form.merge, &mut self.suggestions, &mut typing)
        {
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
                if matches!(confirm, Confirm::Delete) {
                    ui.weak("You can restore it from Deleted tags.");
                }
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

/// What was just done, or why it could not be, along the bottom of the window.
fn footer(ui: &mut egui::Ui, message: &str) {
    let frame = egui::Frame::new().inner_margin(Margin::symmetric(18, 8));
    egui::Panel::bottom("manage tags message")
        .resizable(false)
        .frame(frame)
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(message).weak()).wrap());
        });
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
        suggesting: &mut Suggesting,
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
                    Some(vocabulary) => completing(ui, id, edit, vocabulary, suggesting).0,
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

/// A text box that suggests tags. Returns it, and whether a suggestion was
/// just taken.
pub(super) fn completing(
    ui: &mut egui::Ui,
    id: Id,
    edit: egui::TextEdit,
    vocabulary: &Vocabulary,
    suggesting: &mut Suggesting,
) -> (egui::Response, bool) {
    if ui.memory(|memory| memory.has_focus(id)) {
        suggesting.picking |=
            ui.input(|input| input.key_pressed(Key::ArrowUp) || input.key_pressed(Key::ArrowDown));
    }
    // Enter takes a suggestion only once the arrows have picked one: a new name
    // may be the start of another.
    let take = if suggesting.picking {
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
    suggesting.open |= output.is_open;
    let response = output.text_edit.response.response;
    let accepted = output.accepted.is_some();
    if response.changed() || accepted {
        suggesting.picking = false;
    }
    (response, accepted)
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
            ..Vocabulary::default()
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
