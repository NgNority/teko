//! Beside the grid: the latest searches, and the most common tags of what the
//! grid shows, to narrow the search with.

use std::sync::Arc;

use eframe::egui::{self, Align, Id, Layout, RichText, vec2};

use crate::library::Category;
use crate::search::{Counted, Vocabulary, most_common};
use crate::search_bar::SearchBar;
use crate::suggest::colour;
use crate::tag_menu::{self, Choice};

const WIDTH: f32 = 220.0;
const WIDTHS: std::ops::RangeInclusive<f32> = 170.0..=420.0;
/// How many past searches are listed.
const RECENT: usize = 5;

/// A line of the list of tags.
enum Row<'a> {
    Heading(Category),
    Tag(&'a Counted),
}

/// What the window for managing tags is asked to open with.
#[derive(Debug, PartialEq, Eq)]
pub enum Manage {
    /// Whatever it last had chosen.
    Tags,
    /// The tag of this name.
    Tag(String),
}

#[derive(Default)]
pub struct Sidebar {
    /// The tags of the whole library when the list was last made from them.
    everything: (Arc<Vocabulary>, Vec<Counted>),
}

impl Sidebar {
    /// Draws the panel, with the latest searches at the top if `recent`.
    /// `found` holds the common tags of what a search found, or is `None` while
    /// all the files are shown. Returns what to manage, if that was asked for.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        search: &mut SearchBar,
        found: Option<&[Counted]>,
        recent: bool,
    ) -> Option<Manage> {
        let vocabulary = search.vocabulary();
        // A new one means the library changed.
        if !Arc::ptr_eq(&vocabulary, &self.everything.0) {
            let tags = vocabulary.tags.iter();
            let common = most_common(tags.map(|tag| (&*tag.name, tag.category, tag.count)));
            self.everything = (vocabulary, common);
        }
        let panel = egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(WIDTH)
            .size_range(WIDTHS);
        let shown = panel.show(ui, |ui| {
            if recent {
                recent_searches(ui, search);
                ui.separator();
            }
            let manage = tags(ui, search, found.unwrap_or(&self.everything.1));
            ui.take_available_space();
            manage
        });
        shown.inner
    }
}

/// The latest searches, to run again.
fn recent_searches(ui: &mut egui::Ui, search: &mut SearchBar) {
    let recent: Vec<String> = search.past().take(RECENT).map(str::to_owned).collect();
    let mut forget = false;
    ui.horizontal(|ui| {
        ui.strong("Recent searches");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clear = ui
                .add_enabled(!recent.is_empty(), egui::Button::new("Clear"))
                .on_hover_text("Forget past searches");
            forget = clear.clicked();
        });
    });
    if forget {
        search.forget_past();
        return;
    }
    if recent.is_empty() {
        ui.weak("None yet.");
        return;
    }
    let mut run = None;
    for past in recent {
        let on = past == search.text().trim();
        // As wide as the panel, so that it is easy to hit.
        let line = egui::Button::selectable(on, &past)
            .truncate()
            // Keeps the words at the left.
            .right_text("")
            .min_size(vec2(ui.available_width(), 0.0));
        if ui.add(line).on_hover_text(&past).clicked() {
            run = Some(past);
        }
    }
    if let Some(past) = run {
        search.run_past(ui.ctx(), past);
    }
}

/// The common tags, category by category.
fn tags(ui: &mut egui::Ui, search: &mut SearchBar, common: &[Counted]) -> Option<Manage> {
    let mut manage = None;
    ui.horizontal(|ui| {
        ui.strong("Common tags");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Manage").on_hover_text("Manage tags").clicked() {
                manage = Some(Manage::Tags);
            }
        });
    });
    if common.is_empty() {
        ui.weak("No tags.");
        return manage;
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
                    Row::Tag(tag) => manage = tag_row(ui, search, tag).or(manage.take()),
                }
            }
        });
    manage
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
/// which also adds it, and how many pictures have it. A right click offers
/// more, and returns the tag if it is to be edited.
fn tag_row(ui: &mut egui::Ui, search: &mut SearchBar, tag: &Counted) -> Option<Manage> {
    let row = ui.horizontal(|ui| {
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
    let menu = Id::unique(("sidebar tag menu", &tag.name));
    match tag_menu::show(&row.response, menu)? {
        Choice::Add => search.refine(ui.ctx(), &tag.name, false),
        Choice::LeaveOut => search.refine(ui.ctx(), &tag.name, true),
        Choice::Edit => return Some(Manage::Tag(tag.name.clone())),
    }
    None
}

#[cfg(test)]
mod tests;
