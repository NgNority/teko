//! The merged tags, in the window for managing tags: a row for merging more,
//! and each merged name with a button to take its merge back.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Atom, Id, IdSalt, Key, Layout, Margin, Modifiers, RichText, Stroke, UiBuilder,
    vec2,
};

use crate::icons::{Icon, IconButton};
use crate::library::{MergedName, tag_name};
use crate::search::{Vocabulary, Word};
use crate::suggest::colour;

use super::manager::{Suggesting, completing};
use super::merged::Preview;
use super::rules::TagChange;
use super::typed::split_category;

/// Said in the box for the tags to merge while it has none.
const HINT: &str = "Add tags to merge ...";
/// How far the names under a tag are set in.
const INDENT: f32 = 24.0;
/// Where the count of pictures starts on such a row, where there is room.
const COLUMN: f32 = 170.0;
/// The side of the cross that takes a tag out of the box.
const CROSS: f32 = 9.0;

/// What is typed and waiting in this view.
#[derive(Default)]
pub(super) struct Merging {
    /// The names of the tags to merge.
    chips: Vec<String>,
    /// What is being typed after them.
    adding: String,
    /// The tag to keep.
    into: String,
    /// The name whose removal has been asked about.
    pub asked: Option<String>,
    pub confirm: Option<Confirm>,
}

/// What is waiting to be confirmed.
pub(super) enum Confirm {
    Merge { tags: Vec<String>, into: String },
    Remove(Preview),
}

/// What the view asks for.
pub(super) enum Asked {
    Change(TagChange),
    /// Say what removing the merge of this name would do.
    Preview(String),
}

/// What the view is drawn from, and writes to.
pub(super) struct View<'a> {
    pub merged: &'a [MergedName],
    /// What the list of tags is filtered by.
    pub filter: &'a str,
    pub vocabulary: &'a Arc<Vocabulary>,
    pub suggesting: &'a mut Suggesting,
    /// Set if a text box here has the keyboard.
    pub typing: &'a mut bool,
    /// Where to say what could not be done.
    pub message: &'a mut String,
}

pub(super) fn show(ui: &mut egui::Ui, merging: &mut Merging, mut view: View) -> Option<Asked> {
    crate::dialog::heading(ui, "Merged tags");
    ui.add_space(4.0);
    let what = "A merged name still finds and adds the tag that was kept.";
    ui.add(egui::Label::new(RichText::new(what).weak()).wrap());
    ui.separator();
    ui.label("Merge tags");
    merge_row(ui, merging, &mut view);
    ui.separator();
    let mut asked = list(ui, view.merged, view.filter).map(Asked::Preview);
    if let Some(change) = confirm(ui.ctx(), &mut merging.confirm) {
        if matches!(change, TagChange::MergeAll { .. }) {
            merging.chips.clear();
            merging.adding.clear();
            merging.into.clear();
        }
        asked = Some(Asked::Change(change));
    }
    asked
}

/// The tag that `typed` names, by its name or an alias.
fn word<'a>(vocabulary: &'a Vocabulary, typed: &str) -> Option<&'a Word> {
    let name = tag_name(split_category(typed.trim()).1)?;
    let tags = &vocabulary.tags;
    let exact = tags.iter().find(|word| word.name == name);
    exact.or_else(|| tags.iter().find(|word| word.aliases.contains(&name)))
}

/// The box of tags to merge, the one to keep, and the button.
fn merge_row(ui: &mut egui::Ui, merging: &mut Merging, view: &mut View) {
    // One may have gone since it was added, as by an undo.
    let vocabulary = view.vocabulary;
    merging
        .chips
        .retain(|chip| vocabulary.tags.iter().any(|word| word.name == *chip));

    let mut press = false;
    let row = ui.available_width();
    // Room for "into", the button and the gaps.
    let boxes = (row - 116.0).max(160.0);
    // All of them as high as the box of tags with one line in it.
    let height = ui.spacing().interact_size.y + 4.0;
    ui.horizontal_top(|ui| {
        chips_box(ui, merging, view, vec2(boxes * 0.6, height));
        ui.allocate_ui_with_layout(
            vec2(24.0, height),
            Layout::left_to_right(Align::Center),
            |ui| ui.label("into"),
        );
        into_box(ui, merging, view, vec2(boxes * 0.4, height));
        let some = !merging.chips.is_empty() || word(view.vocabulary, &merging.adding).is_some();
        let ready = some && !merging.into.trim().is_empty();
        let size = vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().interact_size.y = height;
            press = ui.add_enabled(ready, egui::Button::new("Merge…")).clicked();
        });
    });
    if press {
        ask_to_merge(merging, view);
    }
}

/// Puts what was typed in the box among the tags to merge, if it names one.
/// Returns whether it did.
fn add_chip(merging: &mut Merging, vocabulary: &Vocabulary) -> bool {
    let Some(word) = word(vocabulary, &merging.adding) else {
        return false;
    };
    if !merging.chips.contains(&word.name) {
        merging.chips.push(word.name.clone());
    }
    merging.adding.clear();
    true
}

fn chips_box(ui: &mut egui::Ui, merging: &mut Merging, view: &mut View, size: egui::Vec2) {
    let id = Id::unique("tags to merge");
    let focused = ui.memory(|memory| memory.has_focus(id));
    let was_empty = merging.adding.is_empty();
    let widgets = &ui.visuals().widgets;
    let stroke = if focused {
        ui.visuals().selection.stroke
    } else {
        Stroke::new(1.0, widgets.noninteractive.bg_stroke.color)
    };
    let margin = Margin::symmetric(3, 1);
    // Inside the margin and the line round the box.
    let room_for_a_line = size.y - 2.0 * (f32::from(margin.top) + 1.0);
    let frame = egui::Frame::new()
        .fill(ui.visuals().text_edit_bg_color())
        .stroke(stroke)
        .corner_radius(widgets.inactive.corner_radius)
        .inner_margin(margin);
    let inner = size.x - f32::from(margin.left + margin.right) - 2.0 * stroke.width;
    frame.show(ui, |ui| {
        ui.set_width(inner);
        ui.spacing_mut().item_spacing = vec2(3.0, 2.0);
        ui.spacing_mut().interact_size.y = room_for_a_line;
        ui.horizontal_wrapped(|ui| {
            let mut removed = None;
            for (place, chip) in merging.chips.iter().enumerate() {
                if chip_button(ui, chip, view.vocabulary) {
                    removed = Some(place);
                }
            }
            if let Some(place) = removed {
                merging.chips.remove(place);
            }
            if focused && was_empty && ui.input(|input| input.key_pressed(Key::Backspace)) {
                merging.chips.pop();
            }
            // The rest of the line, or a line of its own where little is left.
            let mut room = ui.available_size_before_wrap().x;
            if room < 50.0 {
                ui.end_row();
                room = inner;
            }
            let hint = if merging.chips.is_empty() { HINT } else { "" };
            let edit = egui::TextEdit::singleline(&mut merging.adding)
                .id(id)
                .hint_text(hint)
                .frame(egui::Frame::NONE)
                .desired_width(room - 4.0)
                .min_size(vec2(0.0, room_for_a_line));
            let (response, accepted) = completing(ui, id, edit, view.vocabulary, view.suggesting);
            // Enter is done with here, or the grid would open a picture.
            let entered = response.lost_focus()
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
            *view.typing |= entered || response.has_focus();
            let asked = accepted || entered;
            // Also one typed in full and left for the next box.
            if (asked || response.lost_focus())
                && !merging.adding.trim().is_empty()
                && !add_chip(merging, view.vocabulary)
                && asked
            {
                *view.message = format!("There is no tag called {}.", merging.adding.trim());
            }
            if asked {
                response.request_focus();
            }
        });
    });
}

/// A tag in the box, with a cross in its middle line to take it out. Returns
/// whether it was pressed.
fn chip_button(ui: &mut egui::Ui, name: &str, vocabulary: &Vocabulary) -> bool {
    let cross = IdSalt::new("cross");
    let text = match word(vocabulary, name) {
        Some(word) => RichText::new(name).color(colour(word.category, ui.visuals().dark_mode)),
        None => RichText::new(name),
    };
    let button = egui::Button::new((text, Atom::custom(cross, vec2(CROSS, CROSS))));
    let response = button.atom_ui(ui);
    if let Some(rect) = response.rect(cross) {
        let colour = ui.style().interact(&response.response).fg_stroke.color;
        Icon::Close.paint(ui.painter(), rect, CROSS * 1.5, colour);
    }
    response
        .response
        .on_hover_text("Take out of the box")
        .clicked()
}

fn into_box(ui: &mut egui::Ui, merging: &mut Merging, view: &mut View, size: egui::Vec2) {
    let id = Id::unique("tag to keep");
    let dark = ui.visuals().dark_mode;
    let colour = word(view.vocabulary, &merging.into).map(|word| colour(word.category, dark));
    let edit = egui::TextEdit::singleline(&mut merging.into)
        .id(id)
        .hint_text("The tag to keep")
        .text_color_opt(colour)
        .desired_width(size.x - 8.0)
        .min_size(vec2(0.0, size.y));
    let (response, accepted) = completing(ui, id, edit, view.vocabulary, view.suggesting);
    let entered = response.lost_focus()
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
    *view.typing |= entered || response.has_focus();
    if accepted {
        // A suggestion comes with a space after it, for the next word.
        merging.into.truncate(merging.into.trim_end().len());
    }
    if entered && !accepted && !merging.into.trim().is_empty() {
        ask_to_merge(merging, view);
    }
}

/// Puts the merge up to be confirmed, or says why it cannot be made.
fn ask_to_merge(merging: &mut Merging, view: &mut View) {
    add_chip(merging, view.vocabulary);
    if merging.chips.is_empty() {
        return;
    }
    let Some(into) = word(view.vocabulary, &merging.into) else {
        *view.message = format!("There is no tag called {}.", merging.into.trim());
        return;
    };
    if merging.chips.contains(&into.name) {
        *view.message = format!(
            "{} is the tag to keep, so take it out of the box.",
            into.name
        );
        return;
    }
    merging.confirm = Some(Confirm::Merge {
        tags: merging.chips.clone(),
        into: into.name.clone(),
    });
}

/// The merged names: under the tags they lead to, then those from before merges
/// were recorded. Returns the one whose cross was pressed.
fn list(ui: &mut egui::Ui, merged: &[MergedName], filter: &str) -> Option<String> {
    let fits = |name: &&MergedName| name.name.contains(filter) || name.into.name.contains(filter);
    let recorded: Vec<&MergedName> = merged
        .iter()
        .filter(fits)
        .filter(|name| name.was_on.is_some())
        .collect();
    let mut before: Vec<&MergedName> = merged
        .iter()
        .filter(fits)
        .filter(|name| name.was_on.is_none())
        .collect();
    before.sort_by(|a, b| a.name.cmp(&b.name));
    if recorded.is_empty() && before.is_empty() {
        ui.weak(if merged.is_empty() {
            "No merged tags."
        } else {
            "No tag fits."
        });
        return None;
    }

    let mut pressed = None;
    egui::ScrollArea::vertical()
        .id_salt("merged tags")
        .auto_shrink(false)
        .show(ui, |ui| {
            let dark = ui.visuals().dark_mode;
            let column = COLUMN.min(ui.available_width() * 0.5);
            let mut tag = None;
            for name in &recorded {
                if tag != Some(name.into.id) {
                    tag = Some(name.into.id);
                    row(ui, |ui| {
                        let into =
                            RichText::new(&name.into.name).color(colour(name.into.category, dark));
                        ui.add(egui::Label::new(into).truncate());
                        ui.add_space(8.0);
                        ui.weak(pictures(name.given));
                    });
                }
                let cross = removable_row(ui, |ui| {
                    ui.add_space(INDENT);
                    let size = vec2(column, ui.available_height());
                    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(column);
                        ui.add(egui::Label::new(&name.name).truncate());
                    });
                    let was_on = name.was_on.unwrap_or(0);
                    ui.weak(format!("was on {}", pictures(was_on)));
                });
                if cross {
                    pressed = Some(name.name.clone());
                }
            }
            if before.is_empty() {
                return;
            }
            if !recorded.is_empty() {
                ui.separator();
            }
            ui.label("Made before this update");
            let what = "A merge, a rename or an alias you added. Only the name was kept, so the \
                        app can’t tell which of these it was.";
            ui.add(egui::Label::new(RichText::new(what).weak()).wrap());
            ui.add_space(4.0);
            for name in &before {
                let cross = removable_row(ui, |ui| {
                    ui.add_space(INDENT);
                    ui.label(&name.name);
                    ui.weak("→");
                    let into =
                        RichText::new(&name.into.name).color(colour(name.into.category, dark));
                    ui.add(egui::Label::new(into).truncate());
                });
                if cross {
                    pressed = Some(name.name.clone());
                }
            }
        });
    pressed
}

/// One line of the list.
fn row(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    // A library can have very many.
    if ui.is_rect_visible(rect) {
        let inside = UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(inside, contents);
    }
}

/// A line with a cross at its end. Returns whether that was pressed.
fn removable_row(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut pressed = false;
    row(ui, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = IconButton {
                icon: Icon::Close,
                name: "Remove this merge",
                size: vec2(24.0, ui.spacing().interact_size.y),
                icon_size: 11.0,
                selected: false,
                frame: true,
            };
            pressed = button.show(ui).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), contents);
        });
    });
    pressed
}

fn pictures(count: usize) -> String {
    match count {
        1 => "1 picture".to_owned(),
        count => format!("{count} pictures"),
    }
}

/// The window that asks for a yes, if something waits for one.
fn confirm(ctx: &egui::Context, waiting: &mut Option<Confirm>) -> Option<TagChange> {
    let confirm = waiting.as_ref()?;
    let (question, what, yes, change) = match confirm {
        Confirm::Merge { tags, into } => (
            format!("Merge {} into {into}?", tags.join(", ")),
            vec!["You can remove a merge later, under Merged tags.".to_owned()],
            "Merge",
            TagChange::MergeAll {
                tags: tags.clone(),
                into: into.clone(),
            },
        ),
        Confirm::Remove(preview) => (
            if preview.recorded {
                format!(
                    "Remove the merge of {} into {}?",
                    preview.name, preview.into
                )
            } else {
                format!("Make {} its own tag again?", preview.name)
            },
            consequences(preview),
            if preview.recorded {
                "Remove merge"
            } else {
                "Remove"
            },
            TagChange::RemoveMerge(preview.name.clone()),
        ),
    };
    let mut answer = None;
    let mut answered = false;
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(16);
    let modal = egui::Modal::new(Id::unique("confirm merge change")).frame(frame);
    modal.show(ctx, |ui| {
        ui.set_max_width(400.0);
        ui.label(question);
        for line in what {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(line).weak()).wrap());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(yes).clicked() {
                answer = Some(change);
                answered = true;
            }
            answered |= ui.button("Cancel").clicked();
        });
    });
    if answered {
        *waiting = None;
    }
    answer
}

/// What removing a merge will do, a paragraph each.
fn consequences(preview: &Preview) -> Vec<String> {
    let Preview {
        name,
        into,
        recorded,
        had,
        pictures: back,
    } = preview;
    if *recorded {
        let on = match *back {
            0 => format!(
                "{name} comes back as its own tag, with its category, aliases and implied tags. \
                 No picture gets it."
            ),
            _ if back != had => format!(
                "{name} comes back as its own tag, on {} (it was on {had} when merged), with its \
                 category, aliases and implied tags.",
                pictures(*back)
            ),
            1 => format!(
                "{name} comes back as its own tag, on the 1 picture that had it, with its \
                 category, aliases and implied tags."
            ),
            _ => format!(
                "{name} comes back as its own tag, on the {back} pictures that had it, with its \
                 category, aliases and implied tags."
            ),
        };
        vec![
            on,
            format!(
                "{into} comes off those pictures, unless they already had it before the merge. \
                 Changes you made since then stay."
            ),
        ]
    } else {
        let on = match *back {
            0 => format!("No tagger found {name} itself on any picture, so it comes back on none."),
            _ => format!(
                "It goes back on {} where a tagger found {name} itself.",
                pictures(*back)
            ),
        };
        let mut lines = vec![on];
        if *back > 0 {
            lines.push(format!(
                "{into} comes off those, unless the tagger found that too."
            ));
        }
        lines.push(format!(
            "Tags you added by hand or imported can’t be told apart, so they stay as {into}, as \
             do any aliases and implied tags it had."
        ));
        lines
    }
}
