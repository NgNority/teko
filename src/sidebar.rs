//! Beside the grid: saved searches, and the most common tags of what the grid
//! shows, to narrow the search with.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Align, Id, Key, Layout, Modifiers, RichText, vec2};

use crate::library::{Category, SavedSearch};
use crate::saved::{Request, Saved, State};
use crate::search::{Counted, Vocabulary, most_common};
use crate::search_bar::SearchBar;
use crate::suggest::colour;

const WIDTH: f32 = 220.0;
const WIDTHS: std::ops::RangeInclusive<f32> = 170.0..=420.0;
/// The share of the height the saved searches may take before they scroll.
const SAVED_SHARE: f32 = 0.35;

/// The name being typed.
struct Naming {
    /// The saved search being renamed, or `None` to save the current one.
    renaming: Option<String>,
    name: String,
    /// Set to give the box the keyboard.
    focus: bool,
}

/// A line of the list of tags.
enum Row<'a> {
    Heading(Category),
    Tag(&'a Counted),
}

pub struct Sidebar {
    saved: Saved,
    naming: Option<Naming>,
    /// The tags of the whole library when the list was last made from them.
    everything: (Arc<Vocabulary>, Vec<Counted>),
    /// Whether the saved searches have been asked for.
    asked: bool,
}

impl Sidebar {
    /// Keeps saved searches in the library in `file`.
    pub fn new(file: PathBuf, ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        Self {
            saved: Saved::start(file, move || ctx.request_repaint()),
            naming: None,
            everything: Default::default(),
            asked: false,
        }
    }

    /// Draws the panel. `found` holds the common tags of what a search found,
    /// or is `None` while all the files are shown.
    pub fn show(&mut self, ui: &mut egui::Ui, search: &mut SearchBar, found: Option<&[Counted]>) {
        let vocabulary = search.vocabulary();
        // A new one means the library changed, perhaps by an import that
        // brought saved searches.
        if !self.asked || !Arc::ptr_eq(&vocabulary, &self.everything.0) {
            self.asked = true;
            let tags = vocabulary.tags.iter();
            let common = most_common(tags.map(|tag| (&*tag.name, tag.category, tag.count)));
            self.everything = (vocabulary, common);
            self.saved.ask(Request::Read);
        }
        let panel = egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(WIDTH)
            .size_range(WIDTHS);
        panel.show(ui, |ui| {
            self.saved_searches(ui, search);
            ui.separator();
            tags(ui, search, found.unwrap_or(&self.everything.1));
            ui.take_available_space();
        });
    }

    fn saved_searches(&mut self, ui: &mut egui::Ui, search: &mut SearchBar) {
        let state = self.saved.state();
        let current = search.text().trim().to_owned();
        ui.horizontal(|ui| {
            ui.strong("Saved searches");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save = ui
                    .add_enabled(!current.is_empty(), egui::Button::new("Save"))
                    .on_hover_text("Save the current search")
                    .on_disabled_hover_text("Type a search to save it");
                if save.clicked() {
                    self.naming = Some(Naming {
                        renaming: None,
                        name: String::new(),
                        focus: true,
                    });
                }
            });
        });
        self.name_box(ui, &state, &current);
        if let Some(error) = &state.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if state.searches.is_empty() {
            ui.weak("None yet.");
            return;
        }
        let height = (ui.available_height() * SAVED_SHARE).max(60.0);
        let row = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("saved")
            .max_height(height)
            .show_rows(ui, row, state.searches.len(), |ui, visible| {
                for saved in &state.searches[visible] {
                    self.saved_row(ui, search, saved, &current);
                }
            });
    }

    /// The box for the name of a search being saved or renamed.
    fn name_box(&mut self, ui: &mut egui::Ui, state: &State, current: &str) {
        let Some(naming) = &mut self.naming else {
            return;
        };
        let (mut done, mut cancelled) = (false, false);
        let edit = egui::TextEdit::singleline(&mut naming.name)
            .id(Id::unique("saved search name"))
            .hint_text("Name")
            .desired_width(f32::INFINITY);
        let response = ui.add(edit);
        if std::mem::take(&mut naming.focus) {
            response.request_focus();
        }
        if response.lost_focus() {
            // Done with here, or the grid would open a picture or drop its
            // selection.
            let (enter, escape) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::Enter),
                    input.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            done = enter;
            cancelled = escape;
        }
        // Read after the box, so that the button keeps up with the typing.
        let name = naming.name.trim().to_owned();
        let taken = state.searches.iter().any(|saved| saved.name == name)
            && naming.renaming.as_ref() != Some(&name);
        let renaming = naming.renaming.is_some();
        let usable = !name.is_empty() && !(renaming && taken) && (renaming || !current.is_empty());
        ui.horizontal(|ui| {
            let label = match (renaming, taken) {
                (true, _) => "Rename",
                (false, true) => "Replace",
                (false, false) => "Save",
            };
            done |= ui.add_enabled(usable, egui::Button::new(label)).clicked();
            cancelled |= ui.button("Cancel").clicked();
            if taken {
                ui.weak("Name in use");
            }
        });
        if done && usable {
            self.saved.ask(match naming.renaming.take() {
                Some(from) => Request::Rename { from, to: name },
                None => Request::Save(SavedSearch {
                    name,
                    search: current.to_owned(),
                }),
            });
            self.naming = None;
        } else if cancelled {
            self.naming = None;
        }
    }

    fn saved_row(
        &mut self,
        ui: &mut egui::Ui,
        search: &mut SearchBar,
        saved: &SavedSearch,
        current: &str,
    ) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("…", |ui| {
                    if ui.button("Rename").clicked() {
                        self.naming = Some(Naming {
                            renaming: Some(saved.name.clone()),
                            name: saved.name.clone(),
                            focus: true,
                        });
                        ui.close();
                    }
                    let replace = egui::Button::new("Replace with current search");
                    if ui.add_enabled(!current.is_empty(), replace).clicked() {
                        self.saved.ask(Request::Save(SavedSearch {
                            name: saved.name.clone(),
                            search: current.to_owned(),
                        }));
                        ui.close();
                    }
                    ui.menu_button("Delete", |ui| {
                        if ui.button(format!("Delete “{}”", saved.name)).clicked() {
                            self.saved.ask(Request::Delete(saved.name.clone()));
                            ui.close();
                        }
                    });
                });
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let on = saved.search == current;
                    // As wide as the row, so that it is easy to hit.
                    let name = egui::Button::selectable(on, &saved.name)
                        .truncate()
                        // Keeps the name at the left.
                        .right_text("")
                        .min_size(vec2(ui.available_width(), 0.0));
                    let hover = format!("{}\n{}", saved.name, saved.search);
                    if ui.add(name).on_hover_text(hover).clicked() {
                        search.put(ui.ctx(), saved.search.clone());
                    }
                });
            });
        });
    }
}

/// The common tags, category by category.
fn tags(ui: &mut egui::Ui, search: &mut SearchBar, common: &[Counted]) {
    ui.strong("Common tags");
    if common.is_empty() {
        ui.weak("No tags.");
        return;
    }
    let mut rows = Vec::with_capacity(common.len() + 5);
    let mut category = None;
    for tag in common {
        if category != Some(tag.category) {
            category = Some(tag.category);
            rows.push(Row::Heading(tag.category));
        }
        rows.push(Row::Tag(tag));
    }
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("common")
        .auto_shrink(false)
        .show_rows(ui, height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                match *row {
                    Row::Heading(category) => heading(ui, category),
                    Row::Tag(tag) => tag_row(ui, search, tag),
                }
            }
        });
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

/// One tag: buttons to add it to the search and to leave it out, its name,
/// which also adds it, and how many pictures have it.
fn tag_row(ui: &mut egui::Ui, search: &mut SearchBar, tag: &Counted) {
    ui.horizontal(|ui| {
        let add = ui.small_button("+").on_hover_text("Add to the search");
        let exclude = ui
            .small_button("−")
            .on_hover_text("Leave out of the search");
        if exclude.clicked() {
            search.refine(ui.ctx(), &tag.name, true);
        }
        let mut add = add.clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.weak(tag.count.to_string());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let colour = colour(tag.category, ui.visuals().dark_mode);
                let name = egui::Button::new(RichText::new(&tag.name).color(colour))
                    .frame(false)
                    .truncate();
                add |= ui.add(name).on_hover_text(&tag.name).clicked();
            });
        });
        if add {
            search.refine(ui.ctx(), &tag.name, false);
        }
    });
}

#[cfg(test)]
mod tests;
