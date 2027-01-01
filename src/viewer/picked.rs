//! A small search bar over the top of the picture on screen. Tags picked from
//! those of the picture wait in it, and `/` opens it to type in, until Enter
//! adds what it has to the search.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CompletionPopup, Id, Margin, Rect, RectAlign, Role, Sense, Shadow,
    Stroke, StrokeKind, TextEdit, Vec2, WidgetInfo, pos2, vec2,
};

use crate::icons::Icon;
use crate::search::Vocabulary;
use crate::search_bar::cursor_to_end;
use crate::suggest::{self, LIST_HEIGHT};

/// The most the bar is wide, and how far it keeps from the sides.
const WIDTH: f32 = 440.0;
const SIDES: f32 = 12.0;
const HEIGHT: f32 = 38.0;
/// How far below the top of the picture it is.
const TOP: f32 = 12.0;
/// Between its sides and what is in it, and between those.
const PADDING: f32 = 12.0;
const GAP: f32 = 8.0;
const SEARCH_ICON: f32 = 14.0;
const ENTER_ICON: f32 = 15.0;
/// Its colours are its own, as it lies over a picture like the arrows do.
const FILL: Color32 = Color32::from_gray(0x26);
const EDGE: Color32 = Color32::from_gray(0x4a);
const FAINT: Color32 = Color32::from_gray(0xa0);

/// What is queued, written as a search.
#[derive(Default)]
pub struct Picked {
    text: String,
    /// `/` opened the bar, which stays with nothing in it for as long as its
    /// box has the keys.
    open: bool,
    /// The text as a button or `/` left it. Nothing is suggested for it until
    /// it is typed in.
    untyped: String,
    /// The list of suggestions is open, and has Enter, Esc and the arrows.
    suggesting: bool,
    suggested: suggest::Lines,
}

impl Picked {
    /// The box it is typed in, which may hold the keys.
    pub fn field() -> Id {
        Id::unique("picked tags")
    }

    /// Whether there is a bar: something is queued, or `/` opened it.
    pub fn is_shown(&self) -> bool {
        self.open || !self.text.is_empty()
    }

    /// Whether its list of suggestions is open.
    pub fn suggesting(&self) -> bool {
        self.suggesting
    }

    /// Shows the bar with the keys in its box, ready for a word after what is
    /// queued.
    pub fn open(&mut self, ctx: &egui::Context) {
        self.open = true;
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            self.text.push(' ');
        }
        self.untyped.clone_from(&self.text);
        ctx.memory_mut(|memory| memory.request_focus(Self::field()));
        cursor_to_end(ctx, Self::field(), &self.text);
    }

    /// Empties and closes it, and returns what it had.
    pub fn take(&mut self) -> String {
        self.open = false;
        self.suggesting = false;
        std::mem::take(&mut self.text)
    }

    /// Whether the tag `name` is queued, and if so whether to leave it out.
    pub fn holds(&self, name: &str) -> Option<bool> {
        let name = name.to_lowercase();
        self.text.split_whitespace().rev().find_map(|word| {
            let word = word.to_lowercase();
            if word == name {
                Some(false)
            } else {
                (word.strip_prefix('-') == Some(&*name)).then_some(true)
            }
        })
    }

    /// Queues the tag `name`, to add or to leave out, in place of the other way
    /// round.
    pub fn add(&mut self, name: &str, exclude: bool) {
        if self.holds(name) != Some(exclude) {
            self.remove(name);
            if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
            if exclude {
                self.text.push('-');
            }
            self.text.push_str(name);
            self.untyped.clone_from(&self.text);
        }
    }

    /// The same, but takes it out if it is queued that way, as pressing its
    /// button again does.
    pub fn press(&mut self, name: &str, exclude: bool) {
        if self.holds(name) == Some(exclude) {
            self.remove(name);
        } else {
            self.add(name, exclude);
        }
    }

    /// Takes the tag `name` out, however it is queued.
    fn remove(&mut self, name: &str) {
        let name = name.to_lowercase();
        let is_it = |word: &str| {
            let word = word.to_lowercase();
            word == name || word.strip_prefix('-') == Some(&*name)
        };
        if self.text.split_whitespace().any(is_it) {
            let kept: Vec<&str> = self
                .text
                .split_whitespace()
                .filter(|word| !is_it(word))
                .collect();
            self.text = kept.join(" ");
            self.untyped.clone_from(&self.text);
        }
    }

    /// Where the bar is over `area`.
    pub fn rect(area: Rect) -> Rect {
        let width = WIDTH.min(area.width() - 2.0 * SIDES).max(0.0);
        let left = area.center().x - width / 2.0;
        Rect::from_min_size(pos2(left, area.top() + TOP).round(), vec2(width, HEIGHT))
    }

    /// Draws the bar over the top of `area`, if it is shown, with suggestions
    /// from `vocabulary` under it while a word is typed.
    pub fn show(&mut self, ui: &mut egui::Ui, area: Rect, vocabulary: &Arc<Vocabulary>) {
        if !self.is_shown() {
            self.suggesting = false;
            return;
        }
        let rect = Self::rect(area);
        let painter = ui.painter();
        let shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(153),
        };
        painter.add(shadow.as_shape(rect, 8.0));
        painter.rect(rect, 8.0, FILL, Stroke::new(1.0, EDGE), StrokeKind::Inside);

        let icon = |left: f32, size: f32| {
            Rect::from_center_size(pos2(left + size / 2.0, rect.center().y), Vec2::splat(size))
        };
        let search = icon(rect.left() + PADDING, SEARCH_ICON);
        Icon::Search.paint(painter, search, SEARCH_ICON, FAINT);
        let enter = icon(rect.right() - PADDING - ENTER_ICON, ENTER_ICON);
        Icon::Enter.paint(painter, enter, ENTER_ICON, FAINT);

        // The list follows the window's theme, not the bar's.
        let dark = ui.visuals().dark_mode;
        // The box is the whole bar, so that the list is as wide and under it,
        // and a drag or the wheel on it leaves the picture beneath alone.
        let margin = Margin {
            left: (PADDING + SEARCH_ICON + GAP) as i8,
            right: (PADDING + ENTER_ICON + GAP) as i8,
            top: 0,
            bottom: 0,
        };
        let (untyped, suggested) = (&self.untyped, &mut self.suggested);
        let output = ui
            .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                *ui.visuals_mut() = egui::Visuals::dark();
                let edit = TextEdit::singleline(&mut self.text)
                    .hint_text("Search tags and filters")
                    .frame(egui::Frame::NONE.inner_margin(margin))
                    .min_size(rect.size())
                    .align(Align2::LEFT_CENTER)
                    .text_color(Color32::WHITE)
                    .desired_width(rect.width());
                CompletionPopup::new(Self::field())
                    .align(RectAlign::BOTTOM_START)
                    .max_height(LIST_HEIGHT)
                    .show(ui, edit, |query| {
                        if query.text == untyped {
                            return Vec::new();
                        }
                        suggested.for_word(vocabulary, query.word, dark)
                    })
            })
            .inner;
        self.suggesting = output.is_open;
        if output.text_edit.response.response.changed() || output.accepted.is_some() {
            self.untyped.clear();
        }

        // A hint, not a button.
        let hint = "Press Enter to search";
        let hover = ui.interact(enter, Self::field().with("enter"), Sense::hover());
        hover.widget_info(|| WidgetInfo::labeled(Role::Image, true, hint));
        hover.on_hover_text(hint);
        // Left for something else, so that an empty one goes.
        self.open &= ui.memory(|memory| memory.has_focus(Self::field()));
    }
}
