//! The sections about automatic tagging: choosing and running a tagger, and
//! what has been downloaded. Like the sections about the library, they only say
//! what was asked for, but for the choices that are settings.

use std::time::Duration;

use eframe::egui::{
    self, Button, Color32, Label, RadioButton, RichText, Sense, Slider, Stroke, Ui, vec2,
};

use super::library::{Asked, LibraryView, button_width};
use super::{SLIDER, chosen, row, slide, words};
use crate::auto_tagging::Progress;
use crate::bars;
use crate::icons::{Icon, IconButton};
use crate::library::FolderId;
use crate::number::grouped;
use crate::own_taggers::Own;
use crate::settings::{NORMAL, Settings, THRESHOLD, TagWith};
use crate::taggers::{BUILT_IN, Downloaded, Kind, Tagger, gigabytes};

/// The box of the chosen tagger, and the Download and Downloaded marks.
const ACCENT: Color32 = Color32::from_rgb(0x3d, 0x9f, 0xc4);
const DOWNLOADED: Color32 = Color32::from_rgb(0x7d, 0xdc, 0x8a);
/// Under "Retag all pictures".
const WARNING: Color32 = Color32::from_rgb(0xe0, 0xb0, 0x60);
/// The button of "Retag all".
const DANGER: Color32 = Color32::from_rgb(0xb3, 0x37, 0x2f);
/// The size of each button of the section.
const BUTTON: egui::Vec2 = vec2(112.0, 26.0);
/// The drop-down of models, and the button beside it.
const MODELS: f32 = 196.0;
const STATUS: egui::Vec2 = vec2(32.0, 28.0);
/// With less than this beside its controls, a tagger's words go above them.
const CHOICE: f32 = 170.0;
/// The word beside the threshold slider.
const WORD: f32 = 76.0;
/// How near the middle the slider settles on it.
const SNAP: u8 = 3;

/// What the sections about automatic tagging show.
#[derive(Default)]
pub struct TaggingView<'a> {
    /// Whether this kind of computer can run a tagger.
    pub available: bool,
    /// Whether tagging will be slow, for want of a graphics card.
    pub slow: bool,
    pub downloaded: &'a [Downloaded],
    /// Those on their way, in percent.
    pub downloading: Vec<(&'static Tagger, u8)>,
    /// What to say of those of them that nothing is arriving for.
    pub stalled: Vec<(&'static Tagger, String)>,
    /// Downloads that did not finish and are not going on, with the room each
    /// takes.
    pub unfinished: &'a [(&'static Tagger, u64)],
    pub deleting: &'a [&'static Tagger],
    /// The user's own taggers.
    pub own: &'a [Own],
    /// Whether the files of one are being picked.
    pub choosing: bool,
    /// Why the files picked last cannot be a tagger.
    pub refused: Option<&'a str>,
    /// What could not be downloaded or deleted.
    pub failures: &'a [(&'static Tagger, String)],
    /// What background tagging could not do.
    pub notices: &'a [String],
    /// Pictures in folders that are on that no tagger has looked at. `None`
    /// until they have been counted.
    pub untagged: Option<usize>,
    /// The run that is going on.
    pub run: Option<Progress>,
    /// How far a new threshold has got through what was tagged before.
    pub applying: Option<(usize, usize)>,
}

impl TaggingView<'_> {
    fn is_downloaded(&self, tagger: &Tagger) -> bool {
        self.downloaded.iter().any(|each| each.tagger == tagger)
    }

    /// Whether the tagger chosen in `settings` can tag.
    fn is_ready(&self, settings: &Settings) -> bool {
        settings.tagger_id().is_some_and(|id| {
            self.downloaded.iter().any(|each| each.tagger.id == id)
                || self
                    .own
                    .iter()
                    .any(|own| own.id == id && own.problem.is_none())
        })
    }
}

/// What came of a frame of the section.
#[derive(Default)]
pub(super) struct Outcome {
    pub changed: bool,
    pub asked: Option<Asked>,
}

pub(super) fn automatic(
    ui: &mut Ui,
    settings: &mut Settings,
    view: &TaggingView<'_>,
    library: &LibraryView<'_>,
    dragged: &mut Option<u8>,
) -> Outcome {
    let mut outcome = Outcome::default();
    if !view.available {
        words(
            ui,
            "Not available on this computer",
            "Automatic tagging needs an Apple silicon Mac, or Windows or Linux on a 64-bit \
             x86 processor.",
        );
        return outcome;
    }
    if view.slow {
        let text = "No graphics card to use was found, so tagging will be slow.";
        let text = RichText::new(text).color(ui.visuals().warn_fg_color);
        ui.add(Label::new(text).wrap());
        ui.add_space(6.0);
    }
    for (number, notice) in view.notices.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.button("Dismiss").clicked() {
                outcome.asked = Some(Asked::DismissTagging(number));
            }
            let text = RichText::new(notice).color(ui.visuals().warn_fg_color);
            ui.add(Label::new(text).wrap());
        });
        ui.add_space(4.0);
    }

    ui.spacing_mut().item_spacing.y = 7.0;
    choice(
        ui,
        settings,
        view,
        Kind::Anime,
        "Anime and illustrations",
        &mut outcome,
    );
    choice(ui, settings, view, Kind::General, "General", &mut outcome);
    own(ui, settings, view, &mut outcome);

    outcome.changed |= threshold(ui, settings, view, dragged);
    ui.separator();
    let ready = view.is_ready(settings);
    if let Some(asked) = finish(ui, settings, view, library, ready) {
        outcome.asked = Some(asked);
    }
    ui.separator();
    if retag(ui, view, library, ready) {
        outcome.asked = Some(Asked::RetagAll);
    }
    outcome
}

/// A tagger's name with its download size after it.
fn named(tagger: &Tagger) -> String {
    // The two files of one model are the same size to a tenth of a gigabyte.
    let size = gigabytes(tagger.download_bytes(true));
    format!("{} ({size})", tagger.name)
}

/// The box for one kind of tagger.
fn choice(
    ui: &mut Ui,
    settings: &mut Settings,
    view: &TaggingView<'_>,
    kind: Kind,
    title: &str,
    outcome: &mut Outcome,
) {
    let chosen = settings.tag_with == kind.into();
    let model = settings.model(kind);
    let line = if chosen {
        Stroke::new(1.0, ACCENT)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    let frame = egui::Frame::new()
        .stroke(line)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 9));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        let controls = MODELS + 8.0 + STATUS.x;
        // Why it failed, or why it is not getting on.
        let mut reasons = view.failures.iter().chain(&view.stalled);
        let trouble = reasons.find(|(tagger, _)| *tagger == model);
        // What was picked at either side.
        let (mut this_kind, mut picked) = (false, None);
        super::beside(
            ui,
            controls,
            CHOICE,
            |ui| {
                ui.horizontal_top(|ui| {
                    let mut pick = ui.add(RadioButton::new(chosen, "")).clicked();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let strong = ui.visuals().strong_text_color();
                        let title = Label::new(RichText::new(title).color(strong))
                            .selectable(false)
                            .sense(Sense::click());
                        pick |= ui.add(title).clicked();
                        let about = RichText::new(model.description).size(12.0);
                        ui.add(Label::new(about).wrap());
                    });
                    this_kind = pick && !chosen;
                });
            },
            |ui| {
                // Narrower where the box has no room for all of it.
                let room = ui.available_width() - ui.spacing().item_spacing.x - STATUS.x;
                egui::ComboBox::from_id_salt(title)
                    .width(MODELS.min(room))
                    .truncate()
                    .selected_text(named(model))
                    .show_ui(ui, |ui| {
                        for tagger in BUILT_IN.iter().filter(|tagger| tagger.kind == kind) {
                            if ui
                                .selectable_label(tagger == model, named(tagger))
                                .clicked()
                            {
                                picked = Some(tagger);
                            }
                        }
                    });
                if let Some(asked) = status(ui, view, model) {
                    outcome.asked = Some(asked);
                }
            },
        );
        if this_kind {
            settings.tag_with = kind.into();
            outcome.changed = true;
        }
        if let Some(tagger) = picked {
            settings.choose(tagger);
            outcome.changed = true;
        }
        if let Some((_, why)) = trouble {
            ui.add_space(4.0);
            let text = RichText::new(why).size(12.0);
            ui.add(Label::new(text.color(ui.visuals().warn_fg_color)).wrap());
        }
    });
}

/// The box for the user's own taggers.
fn own(ui: &mut Ui, settings: &mut Settings, view: &TaggingView<'_>, outcome: &mut Outcome) {
    let chosen = settings.tag_with == TagWith::Own;
    let current = view
        .own
        .iter()
        .position(|own| Some(own.id.as_str()) == settings.own_tagger.as_deref());
    let line = if chosen {
        Stroke::new(1.0, ACCENT)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    let frame = egui::Frame::new()
        .stroke(line)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 9));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        // What was picked at either side.
        let (mut this_kind, mut picked, mut choose) = (false, None, false);
        super::beside(
            ui,
            BUTTON.x,
            CHOICE,
            |ui| {
                ui.horizontal_top(|ui| {
                    let mut pick = ui.add(RadioButton::new(chosen, "")).clicked();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let strong = ui.visuals().strong_text_color();
                        let title = Label::new(RichText::new("Your own").color(strong))
                            .selectable(false)
                            .sense(Sense::click());
                        pick |= ui.add(title).clicked();
                        let about = "Choose the files of a tagger you already have.";
                        ui.add(Label::new(RichText::new(about).size(12.0)).wrap());
                    });
                    this_kind = pick;
                });
            },
            |ui| {
                let button = Button::new("Choose files…").min_size(BUTTON);
                choose = ui.add_enabled(!view.choosing, button).clicked();
            },
        );
        if !view.own.is_empty() {
            ui.add_space(6.0);
            ui.scope(|ui| {
                // As high as the button, so that the list is level with it.
                ui.spacing_mut().interact_size.y = STATUS.y;
                ui.horizontal(|ui| {
                    let room = ui.available_width() - ui.spacing().item_spacing.x - STATUS.x;
                    let name = current.map_or("None chosen", |at| view.own[at].name.as_str());
                    egui::ComboBox::from_id_salt("own tagger")
                        .width(MODELS.min(room))
                        .truncate()
                        .selected_text(name)
                        .show_ui(ui, |ui| {
                            for (at, own) in view.own.iter().enumerate() {
                                if ui
                                    .selectable_label(current == Some(at), &own.name)
                                    .clicked()
                                {
                                    picked = Some(at);
                                }
                            }
                        });
                    let button = IconButton {
                        icon: Icon::Close,
                        name: "Remove from the list",
                        size: STATUS,
                        icon_size: 13.0,
                        selected: false,
                        frame: true,
                    };
                    ui.add_enabled_ui(current.is_some(), |ui| {
                    let hover = "Remove from the list. Your files are not deleted, and the tags \
                                 it gave stay.";
                    if button.show(ui).on_hover_text(hover).clicked()
                        && let Some(at) = current
                    {
                        outcome.asked = Some(Asked::RemoveTagger(at));
                    }
                });
                });
            });
        }
        // Its radio button chooses the one last chosen, and picks files if
        // there is none yet.
        if this_kind && !chosen {
            match current.or((!view.own.is_empty()).then_some(0)) {
                Some(at) => picked = Some(at),
                None => choose = true,
            }
        }
        if let Some(own) = picked.and_then(|at| view.own.get(at)) {
            settings.choose_own(&own.id);
            outcome.changed = true;
        }
        if choose && !view.choosing {
            outcome.asked = Some(Asked::ChooseTagger);
        }
        let problem = current
            .and_then(|at| view.own[at].problem.as_deref())
            .map(|why| format!("{why} Choose the files again, or remove it from the list."));
        for why in problem.as_deref().into_iter().chain(view.refused) {
            ui.add_space(4.0);
            let text = RichText::new(why).size(12.0);
            ui.add(Label::new(text.color(ui.visuals().warn_fg_color)).wrap());
        }
    });
}

/// Beside a model: the button that downloads it, how far that has got, or that
/// it is here.
fn status(ui: &mut Ui, view: &TaggingView<'_>, model: &'static Tagger) -> Option<Asked> {
    let downloading = view.downloading.iter().find(|(tagger, _)| *tagger == model);
    if let Some((_, percent)) = downloading {
        // A download that stalls has no news to tell, so this looks by itself.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let text = RichText::new(format!("{percent}%"))
            .size(11.0)
            .color(Color32::WHITE);
        let button = Button::new(text).fill(ui.visuals().selection.bg_fill);
        // No wider than the other marks, or the whole row would move.
        let clicked = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                ui.add_sized(STATUS, button)
            })
            .inner
            .on_hover_text("Cancel the download")
            .clicked();
        return clicked.then_some(Asked::CancelDownload(model));
    }
    if view.is_downloaded(model) {
        let (rect, response) = ui.allocate_exact_size(STATUS, Sense::hover());
        Icon::Check.paint(ui.painter(), rect, 15.0, DOWNLOADED);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Downloaded"));
        response.on_hover_text("Downloaded");
        return None;
    }
    let button = IconButton {
        icon: Icon::Download,
        name: "Download",
        size: STATUS,
        icon_size: 15.0,
        selected: false,
        frame: true,
    };
    let deleting = view.deleting.contains(&model);
    let clicked = ui
        .add_enabled_ui(!deleting, |ui| button.show(ui).clicked())
        .inner;
    clicked.then_some(Asked::Download(model))
}

/// The "Tag threshold" slider of the chosen tagger. Returns whether it has come
/// to rest on a new value.
fn threshold(
    ui: &mut Ui,
    settings: &mut Settings,
    view: &TaggingView<'_>,
    dragged: &mut Option<u8>,
) -> bool {
    let tagger = settings.tagger_id().map(str::to_owned);
    let before = tagger
        .as_deref()
        .map_or(NORMAL, |id| settings.threshold(id));
    let mut value = dragged.unwrap_or(before);
    let mut at_rest = false;
    row(
        ui,
        "Tag threshold",
        "Lower gives more tags, and more wrong ones.",
        SLIDER - 46.0 + WORD,
        |ui| {
            if tagger.is_none() {
                ui.disable();
            }
            let slider = Slider::new(&mut value, THRESHOLD).show_value(false);
            let response = slide(ui, slider);
            if value.abs_diff(NORMAL) <= SNAP {
                value = NORMAL;
            }
            at_rest = chosen(&response);
            *dragged = response.dragged().then_some(value);
            let word = match value {
                ..35 => "More tags",
                66.. => "Fewer tags",
                _ => "Normal",
            };
            let strong = ui.visuals().strong_text_color();
            let word = Label::new(RichText::new(word).color(strong));
            ui.add_sized(vec2(WORD, ui.spacing().interact_size.y), word);
        },
    );
    if let Some((done, total)) = view.applying {
        let text = format!(
            "Applying to tagged pictures, {} of {}…",
            grouped(done),
            grouped(total)
        );
        ui.label(RichText::new(text).size(12.0).color(ACCENT));
    }
    let changed = at_rest && value != before;
    if changed && let Some(id) = &tagger {
        settings.set_threshold(id, value);
        settings.set_unapplied(id, true);
    }
    changed
}

/// Whether "Tag new pictures automatically" is on for any folder with pictures.
fn any_on(library: &LibraryView<'_>) -> bool {
    let on = |folder: FolderId| !library.folders_off.contains(&folder);
    library
        .folders
        .iter()
        .any(|folder| folder.files > 0 && on(folder.id))
}

/// What the line beside "Finish tagging" says.
fn waiting(view: &TaggingView<'_>, library: &LibraryView<'_>) -> String {
    let pictures = |count: usize| match count {
        1 => "1 picture".to_owned(),
        count => format!("{} pictures", grouped(count)),
    };
    let left = view.run.map(|run| run.total.saturating_sub(run.done));
    if let Some(left) = left
        && view.run.is_some_and(|run| run.retagging)
    {
        return format!("Retagging, {} left", pictures(left));
    }
    if library.folders.is_empty() {
        return "Add a folder under Library first.".to_owned();
    }
    let all_off = library
        .folders
        .iter()
        .all(|folder| library.folders_off.contains(&folder.id));
    if all_off && left.is_none() {
        return "No folder is set to be tagged. Choose folders under Library.".to_owned();
    }
    match (view.untagged, left) {
        // Only ones the user asked for.
        (Some(0), Some(left)) => format!("Tagging, {} left", pictures(left)),
        (Some(0), None) => "No pictures are waiting to be tagged.".to_owned(),
        (Some(1), _) => "1 picture is not tagged yet".to_owned(),
        (Some(count), _) => format!("{} pictures are not tagged yet", grouped(count)),
        (None, _) => "Counting the pictures…".to_owned(),
    }
}

/// How many pictures wait, with "Finish tagging", or "Pause" during a run.
fn finish(
    ui: &mut Ui,
    settings: &Settings,
    view: &TaggingView<'_>,
    library: &LibraryView<'_>,
    ready: bool,
) -> Option<Asked> {
    let line = waiting(view, library);
    // A run that waits to be resumed can also be stopped.
    let stops = view
        .run
        .is_some_and(|run| !run.pauses(settings.tagging_paused));
    // Both buttons, with the space between them.
    let width = if stops {
        2.0 * BUTTON.x + 8.0
    } else {
        BUTTON.x
    };
    row_with_button(
        ui,
        width,
        |ui| {
            let strong = ui.visuals().strong_text_color();
            ui.add(Label::new(RichText::new(line).color(strong)).wrap());
            if !ready {
                let text = match settings.tag_with {
                    TagWith::Own => "Choose the files of your tagger first.",
                    _ => "Download the chosen model first.",
                };
                let text = RichText::new(text).size(12.0);
                ui.add(Label::new(text).wrap());
            }
        },
        |ui| match view.run {
            Some(_) => {
                let word = if stops { "Resume" } else { "Pause" };
                let button = Button::new(word).min_size(BUTTON);
                let mut asked = ui.add(button).clicked().then_some(Asked::PauseTagging);
                let stop = Button::new("Stop").min_size(BUTTON);
                if stops && bars::stop_button(ui, "stop in the settings", stop) {
                    asked = Some(Asked::StopTagging);
                }
                asked
            }
            None => {
                let able = ready && view.untagged.is_some_and(|count| count > 0);
                let button = Button::new("Finish tagging")
                    .selected(able)
                    .min_size(BUTTON);
                ui.add_enabled(able, button)
                    .clicked()
                    .then_some(Asked::FinishTagging)
            }
        },
    )
}

/// "Retag all pictures". Returns whether it was pressed.
fn retag(ui: &mut Ui, view: &TaggingView<'_>, library: &LibraryView<'_>, ready: bool) -> bool {
    let able = ready && view.run.is_none() && any_on(library);
    row_with_button(
        ui,
        BUTTON.x,
        |ui| {
            let strong = ui.visuals().strong_text_color();
            ui.label(RichText::new("Retag all pictures").color(strong));
            let text = "This can be intensive, depending on how many pictures you have. It \
                        replaces automatic tags and keeps your own.";
            ui.add(Label::new(RichText::new(text).size(12.0).color(WARNING)).wrap());
        },
        |ui| {
            let mut button = Button::new("Retag all").min_size(BUTTON);
            if able {
                let text = RichText::new("Retag all").color(Color32::WHITE);
                button = Button::new(text).fill(DANGER).min_size(BUTTON);
            }
            ui.add_enabled(able, button).clicked()
        },
    )
}

/// A few lines with the section's buttons beside them, `width` across.
fn row_with_button<R>(
    ui: &mut Ui,
    width: f32,
    lines: impl FnOnce(&mut Ui),
    button: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.add_space(4.0);
    let lines = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        lines(ui);
    };
    let inner = super::beside(ui, width, CHOICE, lines, button);
    ui.add_space(4.0);
    inner
}

/// Every downloaded model and unfinished download, to be deleted.
pub(super) fn downloaded(
    ui: &mut Ui,
    settings: &Settings,
    view: &TaggingView<'_>,
) -> Option<Asked> {
    let small = |ui: &mut Ui, text: &str| {
        ui.add(Label::new(RichText::new(text).size(12.0)).wrap());
    };
    for (_, why) in view.failures {
        let text = RichText::new(why).color(ui.visuals().warn_fg_color);
        ui.add(Label::new(text).wrap());
    }
    if view.downloaded.is_empty() && view.unfinished.is_empty() {
        small(
            ui,
            "Nothing is downloaded yet. Choose a model under Automatic tagging.",
        );
        return None;
    }
    small(ui, &total(view));
    ui.add_space(8.0);
    let mut asked = None;
    for each in view.downloaded {
        let in_use = if settings.tagger_id() == Some(each.tagger.id) {
            ", in use"
        } else {
            ""
        };
        if model(ui, each.tagger, each.bytes, in_use) {
            asked = Some(Asked::DeleteTagger(each.tagger));
        }
    }
    for &(tagger, bytes) in view.unfinished {
        if model(ui, tagger, bytes, ", download not finished") {
            asked = Some(Asked::DeleteTagger(tagger));
        }
    }
    ui.add_space(8.0);
    small(
        ui,
        "Deleting a model keeps the tags it gave. You can download it again at any time.",
    );
    asked
}

/// The line above the list: how much there is, and the room it all takes.
fn total(view: &TaggingView<'_>) -> String {
    let count = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {one}s")),
    };
    let kinds = [
        count(view.downloaded.len(), "model"),
        count(view.unfinished.len(), "unfinished download"),
    ];
    let kinds: Vec<String> = kinds.into_iter().flatten().collect();
    let finished = view.downloaded.iter().map(|each| each.bytes);
    let unfinished = view.unfinished.iter().map(|&(_, bytes)| bytes);
    let bytes = finished.chain(unfinished).sum();
    format!(
        "{}, {} on this computer.",
        kinds.join(" and "),
        gigabytes(bytes)
    )
}

/// The box for one model in the list. Returns whether "Delete" was pressed.
fn model(ui: &mut Ui, tagger: &Tagger, bytes: u64, state: &str) -> bool {
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    let frame = egui::Frame::new()
        .stroke(line)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10));
    let mut delete = false;
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        let width = button_width(ui, "Delete");
        let used = match tagger.kind {
            Kind::Anime => "Anime and illustrations",
            Kind::General => "General",
        };
        super::beside(
            ui,
            width,
            CHOICE,
            |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let strong = ui.visuals().strong_text_color();
                let name = format!("{} ({})", tagger.name, gigabytes(bytes));
                ui.add(Label::new(RichText::new(name).color(strong)).wrap());
                ui.add(Label::new(RichText::new(format!("{used}{state}")).size(12.0)).wrap());
            },
            |ui| delete = ui.button("Delete").clicked(),
        );
    });
    delete
}
