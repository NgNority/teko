//! The sections about the library: its folders, and importing and exporting.
//! They only say what was asked for, which is done elsewhere.

use eframe::egui::{self, Button, Color32, RichText, TextStyle, Ui};

use super::{beside, row, words};
use crate::indexer::FolderStatus;
use crate::library::FolderId;
use crate::taggers::Tagger;

/// With less than this beside a folder's buttons, they go under its name.
const FOLDER: f32 = 220.0;

/// What the sections show.
#[derive(Default)]
pub struct LibraryView<'a> {
    pub folders: &'a [FolderStatus],
    /// Why there is no library.
    pub failed: Option<&'a str>,
    /// What the library is busy with.
    pub activity: Option<String>,
    /// What could not be done, and is not yet dismissed.
    pub notices: &'a [String],
    /// Whether a folder can be chosen: no dialog for one is open.
    pub can_choose: bool,
    /// Whether the library can be exported or imported.
    pub can_transfer: bool,
    /// Whether tags can be imported from text files.
    pub can_read_text: bool,
    /// Whether tags can be exported to text files.
    pub can_write_text: bool,
    /// Whether each folder has "Tag new pictures automatically".
    pub tag_switch: bool,
    /// The folders that have it off.
    pub folders_off: &'a [FolderId],
}

/// What was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    AddFolder,
    CheckForChanges,
    Locate(FolderId),
    Remove(FolderId),
    /// Drop this one of the notices.
    Dismiss(usize),
    ExportLibrary,
    ImportLibrary,
    ImportTextFiles,
    ExportTextFiles,
    /// Switch "Tag new pictures automatically" of this folder.
    TagFolder(FolderId, bool),
    /// Switch "Watch this folder for new pictures" of this folder.
    WatchFolder(FolderId, bool),
    Download(&'static Tagger),
    CancelDownload(&'static Tagger),
    DeleteTagger(&'static Tagger),
    /// Pick the files of a tagger of the user's own.
    ChooseTagger,
    /// Take this one of the user's own taggers out of the list.
    RemoveTagger(usize),
    /// Drop this one of what tagging could not do.
    DismissTagging(usize),
    FinishTagging,
    /// Pause the run that is going on, or resume it.
    PauseTagging,
    /// Give up the run that waits to be resumed.
    StopTagging,
    RetagAll,
}

pub(super) fn folders(ui: &mut Ui, view: &LibraryView<'_>) -> Option<Asked> {
    if let Some(error) = view.failed {
        failed(ui, error);
        return None;
    }
    let mut asked = None;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let add = Button::new("Add folder…").selected(true);
        if ui.add_enabled(view.can_choose, add).clicked() {
            asked = Some(Asked::AddFolder);
        }
        if ui
            .button("Check for changes")
            .on_hover_text("Looks for new, changed, moved and removed files.")
            .clicked()
        {
            asked = Some(Asked::CheckForChanges);
        }
        if let Some(activity) = &view.activity {
            ui.weak(activity);
        }
    });
    // Also in the card behind the window, where they cannot be read well.
    for (number, notice) in view.notices.iter().enumerate() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Dismiss").clicked() {
                asked = Some(Asked::Dismiss(number));
            }
            let text = RichText::new(notice).color(ui.visuals().warn_fg_color);
            ui.add(egui::Label::new(text).wrap());
        });
    }
    ui.add_space(8.0);
    for folder in view.folders {
        asked = card(ui, folder, view).or(asked);
    }
    ui.add_space(6.0);
    let text = "You can also drop a folder on the window. Removing a folder never \
                touches its files, and its tags are kept.";
    ui.add(egui::Label::new(RichText::new(text).size(12.0)).wrap());
    asked
}

/// A folder of the library, with what can be done with it.
fn card(ui: &mut Ui, folder: &FolderStatus, view: &LibraryView<'_>) -> Option<Asked> {
    let can_choose = view.can_choose;
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    egui::Frame::new()
        .stroke(line)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let buttons = button_width(ui, "Locate…") + button_width(ui, "Remove") + 8.0;
            let asked = beside(
                ui,
                buttons,
                FOLDER,
                |ui| about(ui, folder),
                |ui| {
                    let mut asked = None;
                    let locate = ui
                        .add_enabled(can_choose, Button::new("Locate…"))
                        .on_hover_text("Choose where this folder is now, if it moved.");
                    if locate.clicked() {
                        asked = Some(Asked::Locate(folder.id));
                    }
                    if ui
                        .button("Remove")
                        .on_hover_text("Takes it out of the library. Its files are not touched.")
                        .clicked()
                    {
                        asked = Some(Asked::Remove(folder.id));
                    }
                    asked
                },
            );
            ui.separator();
            let mut tag = None;
            if view.tag_switch {
                let mut on = !view.folders_off.contains(&folder.id);
                let switched = ui
                    .checkbox(&mut on, "Tag new pictures automatically")
                    .changed();
                tag = switched.then_some(Asked::TagFolder(folder.id, on));
            }
            let mut watched = folder.watched;
            let switched = ui
                .checkbox(&mut watched, "Watch this folder for new pictures")
                .on_hover_text("Adds pictures as they appear in it, without checking for changes.")
                .changed();
            let watch = switched.then_some(Asked::WatchFolder(folder.id, watched));
            tag.or(watch).or(asked)
        })
        .inner
}

/// Where a folder is, and how many pictures it has.
fn about(ui: &mut Ui, folder: &FolderStatus) {
    ui.spacing_mut().item_spacing.y = 3.0;
    let path = folder.path.display().to_string();
    let strong = ui.visuals().strong_text_color();
    let font = TextStyle::Body.resolve(ui.style());
    let room = ui.available_width();
    let shown = shortened(&path, |text| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), font.clone(), strong);
        galley.size().x <= room
    });
    ui.add(egui::Label::new(RichText::new(shown).color(strong)).truncate())
        .on_hover_text(path);
    if folder.found {
        let mut text = match folder.files {
            1 => "1 picture".to_owned(),
            count => format!("{count} pictures"),
        };
        if folder.missing > 0 {
            text = format!("{text}, {} missing", folder.missing);
        }
        ui.label(RichText::new(text).size(12.0))
            .on_hover_text("Missing files keep their tags, and get them back if they return.");
    } else {
        let text = "Not found, or cannot be read. Its tags are kept.";
        let text = RichText::new(text).size(12.0);
        ui.add(egui::Label::new(text.color(ui.visuals().warn_fg_color)).wrap());
    }
}

/// `path`, or as much of it as `fits`. Whole folders are left out of the
/// middle, so that the folder's own name is still shown and, where there is
/// room, the drive and folders at each end. A name too long by itself loses its
/// own middle.
pub(super) fn shortened(path: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(path) {
        return path.to_owned();
    }
    // Each with the separator after it.
    let mut parts: Vec<&str> = path.split_inclusive(std::path::is_separator).collect();
    // A share starts with two separators, which go with its server's name.
    if let [first, second, server, ..] = parts[..]
        && [first, second]
            .iter()
            .all(|part| part.chars().all(std::path::is_separator))
    {
        let together = &path[..first.len() + second.len() + server.len()];
        parts.splice(..3, [together]);
    }
    let Some((&name, above)) = parts.split_last() else {
        return path.to_owned();
    };
    // Those that start and end with so many of `parts`.
    let cut = |start: usize, end: usize| {
        let left_out = parts[parts.len() - end - 1];
        format!(
            "{}…{}{}",
            parts[..start].concat(),
            &left_out[left_out.trim_end_matches(std::path::is_separator).len()..],
            parts[parts.len() - end..].concat()
        )
    };
    if above.is_empty() || !fits(&cut(0, 1)) {
        return middle_cut(name, fits);
    }

    let (mut start, mut end) = (0, 1);
    let (mut more_start, mut more_end) = (true, true);
    // By turns, the start first for the drive. At least one stays left out.
    while more_start || more_end {
        more_start = more_start && start + end + 1 < parts.len() && fits(&cut(start + 1, end));
        start += usize::from(more_start);
        more_end = more_end && start + end + 1 < parts.len() && fits(&cut(start, end + 1));
        end += usize::from(more_end);
    }
    cut(start, end)
}

/// `name` with as few characters as will do left out of its middle.
fn middle_cut(name: &str, fits: impl Fn(&str) -> bool) -> String {
    let characters: Vec<char> = name.chars().collect();
    let keeping = |kept: usize| {
        let start = characters[..kept / 2].iter();
        let end = characters[characters.len() - (kept - kept / 2)..].iter();
        start.chain(&['…']).chain(end).collect::<String>()
    };
    // The most that fit, between none and all but one.
    let (mut least, mut most) = (0, characters.len().saturating_sub(1));
    while least < most {
        let kept = (least + most).div_ceil(2);
        if fits(&keeping(kept)) {
            least = kept;
        } else {
            most = kept - 1;
        }
    }
    keeping(least)
}

pub(super) fn import_export(ui: &mut Ui, view: &LibraryView<'_>) -> Option<Asked> {
    if let Some(error) = view.failed {
        failed(ui, error);
        return None;
    }
    let mut asked = None;
    let mut action = |ui: &mut Ui, name, explanation, button: &str, enabled, what: Asked| {
        let width = button_width(ui, button);
        let clicked = row(ui, name, explanation, width, |ui| {
            ui.add_enabled(enabled, Button::new(button)).clicked()
        });
        if clicked {
            asked = Some(what);
        }
    };

    part(ui, "Whole library");
    action(
        ui,
        "Move to another computer",
        "Saves your tags and searches in one file, or in a folder with the pictures too.",
        "Export library…",
        view.can_transfer,
        Asked::ExportLibrary,
    );
    action(
        ui,
        "Bring in a library",
        "Adds what was exported on another computer.",
        "Import library…",
        view.can_transfer,
        Asked::ImportLibrary,
    );
    ui.separator();
    part(ui, "Text files beside pictures");
    action(
        ui,
        "Import tags",
        "Looks for picture.jpg.txt or picture.txt, and shows what it found first.",
        "Import from text files…",
        view.can_read_text,
        Asked::ImportTextFiles,
    );
    action(
        ui,
        "Export tags",
        "Writes a text file for each picture that has tags or a rating, into a folder you \
         choose. Files already there are kept. For only some pictures, right-click them.",
        "Export all…",
        view.can_write_text,
        Asked::ExportTextFiles,
    );
    asked
}

/// The title over a part of a section.
fn part(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).size(12.0));
}

fn failed(ui: &mut Ui, error: &str) {
    words(ui, "Could not open the library", error);
}

/// How wide a button with these words is.
pub(super) fn button_width(ui: &Ui, text: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    galley.size().x.ceil() + 2.0 * ui.spacing().button_padding.x
}
