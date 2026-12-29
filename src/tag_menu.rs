//! What a tag can be asked to do, in the sidebar and in the tags panel: the
//! buttons before its name, and what a right click on it offers.

use eframe::egui::{Button, Id, Popup, Response, SetOpenCommand, Ui};

/// The least width of the menu.
const WIDTH: f32 = 190.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Add,
    LeaveOut,
    Edit,
}

/// The buttons before a tag: to add it to the search, and to leave it out.
/// `on` is the one to show as pressed already: `false` the first, `true` the
/// second. Returns which was clicked, in the same way.
pub fn buttons(ui: &mut Ui, on: Option<bool>) -> Option<bool> {
    let mut clicked = None;
    for (exclude, text, hover) in [
        (false, "+", "Add to the search"),
        (true, "−", "Leave out of the search"),
    ] {
        let button = Button::new(text).small().selected(on == Some(exclude));
        if ui.add(button).on_hover_text(hover).clicked() {
            clicked = Some(exclude);
        }
    }
    clicked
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
