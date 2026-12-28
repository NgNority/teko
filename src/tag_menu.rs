//! What a right click on a tag offers, in the sidebar and in the tags panel.

use eframe::egui::{Button, Id, Popup, Response, SetOpenCommand};

/// The least width of the menu.
const WIDTH: f32 = 190.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Add,
    LeaveOut,
    Edit,
}

/// Opens the menu at a right click anywhere on `row`, which shows one tag, and
/// draws it while it is open. `id` belongs to that tag in that list, so that
/// the menu stays with its tag while the list scrolls or changes. Returns what
/// was chosen.
pub fn show(row: &Response, id: Id) -> Option<Choice> {
    let open = if row.container_secondary_clicked() {
        Some(SetOpenCommand::Bool(true))
    } else if row.container_clicked() {
        Some(SetOpenCommand::Bool(false))
    } else {
        None
    };
    let mut choice = None;
    Popup::menu(row)
        .id(id)
        .open_memory(open)
        .at_pointer_fixed()
        .show(|ui| {
            ui.set_min_width(WIDTH);
            let mut item = |ui: &mut eframe::egui::Ui, text: &str, this: Choice| {
                // Nothing at the right, to keep the words at the left.
                if ui.add(Button::new(text).right_text("")).clicked() {
                    choice = Some(this);
                }
            };
            item(ui, "Add to the search", Choice::Add);
            item(ui, "Leave out of the search", Choice::LeaveOut);
            ui.separator();
            item(ui, "Edit this tag…", Choice::Edit);
        });
    choice
}
