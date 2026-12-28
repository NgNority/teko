//! The saved searches, in a list that opens from a button beside the search
//! box.

use std::path::PathBuf;

use eframe::egui::containers::menu::SubMenuButton;
use eframe::egui::{
    self, Align, Id, Key, Layout, Modifiers, Popup, PopupCloseBehavior, RectAlign, vec2,
};

use crate::icons::{Icon, IconButton};
use crate::library::SavedSearch;
use crate::saved::{Request, Saved, State};

const WIDTH: f32 = 250.0;
/// The most height of the names before they scroll.
const MOST_HEIGHT: f32 = 320.0;

/// The name being typed.
struct Naming {
    /// The saved search being renamed, or `None` to save the current one.
    renaming: Option<String>,
    name: String,
    /// Set to give the box the keyboard.
    focus: bool,
}

/// What was done in the list.
#[derive(Default)]
struct Done {
    /// The search to run.
    run: Option<String>,
    /// A `…` menu was used, which closes all menus, this list too.
    stay_open: bool,
}

pub struct SavedMenu {
    saved: Saved,
    open: bool,
    naming: Option<Naming>,
    /// Whether the saved searches have been asked for.
    asked: bool,
}

impl SavedMenu {
    /// Keeps saved searches in the library in `file`.
    pub fn new(file: PathBuf, ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        Self {
            saved: Saved::start(file, move || ctx.request_repaint()),
            open: false,
            naming: None,
            asked: false,
        }
    }

    /// Draws the button, and the list while it is open. `current` is what is
    /// searched for. Returns a saved search to run.
    pub fn show(&mut self, ui: &mut egui::Ui, current: &str) -> Option<String> {
        let button = IconButton {
            icon: Icon::Bookmark,
            name: "Saved searches",
            size: vec2(32.0, ui.spacing().interact_size.y),
            icon_size: 15.0,
            selected: self.open,
            frame: true,
        };
        let button = button.show(ui);
        if button.clicked() {
            self.open = !self.open;
            self.naming = None;
        }
        // Read at once, so that they are there when the list is first opened,
        // and again each time, as an import may have brought more.
        if !std::mem::replace(&mut self.asked, true) || (button.clicked() && self.open) {
            self.saved.ask(Request::Read);
        }

        let was_open = self.open;
        let mut open = self.open;
        let mut done = Done::default();
        Popup::menu(&button)
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .align(RectAlign::BOTTOM_END)
            .gap(4.0)
            .width(WIDTH)
            .show(|ui| self.list(ui, current, &mut done));
        self.open = done.run.is_none() && (open || done.stay_open);
        if !self.open {
            self.naming = None;
        }
        // An Esc that closed the list should not also drop the selection.
        if was_open {
            ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        }
        done.run
    }

    fn list(&mut self, ui: &mut egui::Ui, current: &str, done: &mut Done) {
        ui.set_width(WIDTH);
        let state = self.saved.state();
        ui.strong("Saved searches");
        if let Some(error) = &state.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if state.searches.is_empty() {
            ui.weak("None yet.");
        } else {
            let row = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .max_height(MOST_HEIGHT)
                .show_rows(ui, row, state.searches.len(), |ui, visible| {
                    for saved in &state.searches[visible] {
                        self.row(ui, saved, current, done);
                    }
                });
        }
        ui.separator();
        if self.naming.is_some() {
            self.name_box(ui, &state, current);
            return;
        }
        let save = ui
            .add_enabled(!current.is_empty(), egui::Button::new("Save this search"))
            .on_disabled_hover_text("Type a search to save it");
        if save.clicked() {
            self.naming = Some(Naming {
                renaming: None,
                name: String::new(),
                focus: true,
            });
        }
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
            // A menu's style leaves the words on the box's edge.
            .margin(egui::Margin::symmetric(8, 4))
            .desired_width(f32::INFINITY);
        let response = ui.add(edit);
        if std::mem::take(&mut naming.focus) {
            response.request_focus();
        }
        if response.lost_focus() {
            // Done with here, or the grid would open a picture or drop its
            // selection, and the list would close.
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

    fn row(&mut self, ui: &mut egui::Ui, saved: &SavedSearch, current: &str, done: &mut Done) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                SubMenuButton::from_button(egui::Button::new("…")).ui(ui, |ui| {
                    if ui.button("Rename").clicked() {
                        self.naming = Some(Naming {
                            renaming: Some(saved.name.clone()),
                            name: saved.name.clone(),
                            focus: true,
                        });
                        done.stay_open = true;
                        ui.close();
                    }
                    let replace = egui::Button::new("Replace with current search");
                    if ui.add_enabled(!current.is_empty(), replace).clicked() {
                        self.saved.ask(Request::Save(SavedSearch {
                            name: saved.name.clone(),
                            search: current.to_owned(),
                        }));
                        done.stay_open = true;
                        ui.close();
                    }
                    ui.menu_button("Delete", |ui| {
                        if ui.button(format!("Delete “{}”", saved.name)).clicked() {
                            self.saved.ask(Request::Delete(saved.name.clone()));
                            done.stay_open = true;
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
                        done.run = Some(saved.search.clone());
                    }
                });
            });
        });
    }

    #[cfg(test)]
    pub fn searches(&self) -> std::sync::Arc<[SavedSearch]> {
        self.saved.state().searches
    }

    #[cfg(test)]
    pub fn naming(&self) -> bool {
        self.naming.is_some()
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.open
    }
}
