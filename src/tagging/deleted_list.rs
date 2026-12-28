//! The deleted tags, in the window for managing tags, each with a button to
//! put it back.

use eframe::egui::{self, Align, Layout, RichText};

use crate::library::DeletedTag;
use crate::suggest::colour;

/// Every deleted tag whose name or an alias holds `filter`. Returns the name of
/// one to restore.
pub(super) fn show(ui: &mut egui::Ui, tags: &[DeletedTag], filter: &str) -> Option<String> {
    crate::dialog::heading(ui, "Deleted tags");
    ui.add_space(4.0);
    let what = "Taggers leave these out. Restore puts a tag back on the pictures that had it, \
                with its aliases and implied tags.";
    ui.add(egui::Label::new(RichText::new(what).weak()).wrap());
    ui.separator();

    let shown: Vec<&DeletedTag> = tags.iter().filter(|tag| fits(tag, filter)).collect();
    if shown.is_empty() {
        ui.weak(if tags.is_empty() {
            "No deleted tags."
        } else {
            "No tag fits."
        });
        return None;
    }
    let mut restore = None;
    // Two lines of text to a row, all of one height, so that only those in view
    // are laid out.
    let height = 2.0 * ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
    egui::ScrollArea::vertical()
        .id_salt("deleted tags")
        .auto_shrink(false)
        .show_rows(ui, height, shown.len(), |ui, rows| {
            for tag in &shown[rows] {
                let size = egui::vec2(ui.available_width(), height);
                ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                    ui.set_min_height(height);
                    let (button, hint) = match tag.category {
                        Some(_) => ("Restore", "Put this tag back"),
                        None => ("Allow again", "Let taggers give this tag again"),
                    };
                    if ui.button(button).on_hover_text(hint).clicked() {
                        restore = Some(tag.name.clone());
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let mut name = RichText::new(&tag.name);
                        if let Some(category) = tag.category {
                            name = name.color(colour(category, ui.visuals().dark_mode));
                        }
                        ui.add(egui::Label::new(name).truncate());
                        let about = about(tag);
                        ui.add(egui::Label::new(RichText::new(about).weak()).truncate());
                    });
                });
            }
        });
    restore
}

fn fits(tag: &DeletedTag, filter: &str) -> bool {
    tag.name.contains(filter) || tag.aliases.iter().any(|alias| alias.contains(filter))
}

/// What restoring the tag would bring.
fn about(tag: &DeletedTag) -> String {
    if tag.category.is_none() {
        return "Only its name was kept, not its pictures.".to_owned();
    }
    let mut about = match tag.pictures {
        1 => "1 picture".to_owned(),
        count => format!("{count} pictures"),
    };
    if !tag.aliases.is_empty() {
        about.push_str(&format!(" · also {}", tag.aliases.join(", ")));
    }
    if tag.in_use {
        about.push_str(" · a tag has this name again");
    }
    about
}
