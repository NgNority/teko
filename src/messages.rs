//! What the app has to say: a card over the bottom of the grid or of the one
//! picture shown, so that nothing moves when a message comes or goes. It shows
//! the latest one, and how many more there are.

use eframe::egui::{
    self, Align, Align2, Area, Button, Color32, Id, Layout, Margin, Order, Rect, Spinner,
    TextStyle, Ui, pos2, text::LayoutJob, vec2,
};

use crate::number::grouped;

/// The widest the card is, and the narrowest, however little room the grid has.
const WIDTH: f32 = 500.0;
const NARROWEST: f32 = 280.0;
/// How far the card stays from the bottom of the grid.
const ABOVE: f32 = 14.0;
/// The room inside its edges.
const PADDING: Margin = Margin::symmetric(14, 12);
/// Between the words and the buttons.
const GAP: f32 = 10.0;
/// With less than this beside the buttons, they go under the words.
const WORDS: f32 = 240.0;
/// The height of the buttons.
const BUTTON: f32 = 26.0;
/// A longer message is cut off, and said in full on pointing at it.
const ROWS: usize = 4;

/// Who a message can be dismissed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Folders,
    TagFiles,
    Tagging,
    /// Downloading and deleting taggers.
    Taggers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Something still going on. It goes by itself.
    Busy(String),
    /// Tags found in text files, to import or not.
    Offer {
        text: String,
        /// Whether an import can be started now.
        can_import: bool,
    },
    /// How something went, or what could not be done, until dismissed.
    Notice {
        text: String,
        /// Something went wrong.
        problem: bool,
        of: Of,
        /// Which of theirs it is.
        place: usize,
    },
}

impl Message {
    /// Whether this is `other`, seen again.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            // Its words change as it goes.
            (Self::Busy(_), Self::Busy(_)) => true,
            (Self::Offer { text, .. }, Self::Offer { text: other, .. }) => text == other,
            (
                Self::Notice { text, of, .. },
                Self::Notice {
                    text: other,
                    of: theirs,
                    ..
                },
            ) => of == theirs && text == other,
            _ => false,
        }
    }
}

/// What was clicked on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Dismiss(Of, usize),
    Import,
    Decline,
}

/// The card, and what it has to know between frames.
#[derive(Default)]
pub struct Messages {
    /// The messages there are, the latest to come last.
    order: Vec<Message>,
}

impl Messages {
    /// Shows the latest of `messages` over the bottom of `space`, if there are
    /// any. Call every frame, so that it is known which came last.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        space: Rect,
        messages: &[Message],
    ) -> Option<Answer> {
        self.order
            .retain(|seen| messages.iter().any(|message| message.same(seen)));
        for message in messages {
            if !self.order.iter().any(|seen| seen.same(message)) {
                self.order.push(message.clone());
            }
        }
        let latest = self.order.last()?;
        let message = messages.iter().find(|message| message.same(latest))?;
        let more = messages.len() - 1;

        let room = ctx.content_rect().width() - 16.0;
        let width = (space.width() * 0.92).clamp(NARROWEST, WIDTH).min(room);
        let mut answer = None;
        Area::new(Id::unique("messages"))
            // Under menus and the windows over the app.
            .order(Order::Middle)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(pos2(space.center().x, space.bottom() - ABOVE))
            .fade_in(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style())
                    .inner_margin(PADDING)
                    .corner_radius(10);
                let edges = frame.total_margin().sum().x;
                frame.show(ui, |ui| {
                    ui.set_width(width - edges);
                    answer = contents(ui, message);
                    if more > 0 {
                        ui.add_space(4.0);
                        let more = match more {
                            1 => "1 more message".to_owned(),
                            count => format!("{} more messages", grouped(count)),
                        };
                        ui.label(egui::RichText::new(more).size(12.0).weak());
                    }
                });
            });
        answer
    }
}

/// The words of a message with its buttons, beside them or under them.
fn contents(ui: &mut Ui, message: &Message) -> Option<Answer> {
    ui.spacing_mut().interact_size.y = BUTTON;
    ui.spacing_mut().item_spacing.x = 8.0;
    let (text, colour) = match message {
        Message::Busy(text) | Message::Offer { text, .. } => (text, ui.visuals().text_color()),
        Message::Notice { text, problem, .. } => {
            let visuals = ui.visuals();
            let colour = if *problem {
                visuals.warn_fg_color
            } else {
                visuals.text_color()
            };
            (text, colour)
        }
    };
    // Before the words.
    let spinner = match message {
        Message::Busy(_) => ui.spacing().interact_size.y + 8.0,
        _ => 0.0,
    };
    let names: &[&str] = match message {
        Message::Busy(_) => &[],
        Message::Offer { .. } => &["Import", "No thanks"],
        Message::Notice { .. } => &["Dismiss"],
    };
    let buttons: f32 = names
        .iter()
        .map(|name| button_width(ui, name) + 8.0)
        .sum::<f32>()
        + GAP
        - 8.0;

    let room = ui.available_width();
    let beside = !names.is_empty() && room - buttons >= WORDS;
    let width = if beside { room - buttons } else { room } - spinner;
    let font = TextStyle::Body.resolve(ui.style());
    let mut job = LayoutJob::simple(text.clone(), font, colour, width);
    job.wrap.max_rows = ROWS;
    let height = ui.painter().layout_job(job.clone()).size().y;

    let words = |ui: &mut Ui| {
        if spinner > 0.0 {
            ui.add(Spinner::new());
        }
        ui.add(egui::Label::new(job).wrap());
    };
    let mut answer = None;
    if beside {
        let size = vec2(room, height.max(BUTTON));
        // The buttons first, so that the words get what they leave.
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            for name in names.iter().rev() {
                answer = button(ui, message, name).or(answer);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), words);
        });
    } else {
        ui.horizontal(words);
        if !names.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for name in names {
                    answer = button(ui, message, name).or(answer);
                }
            });
        }
    }
    answer
}

/// One of a message's buttons. Returns its answer if it was clicked.
fn button(ui: &mut Ui, message: &Message, name: &str) -> Option<Answer> {
    let (enabled, answer, hover) = match (message, name) {
        (Message::Offer { can_import, .. }, "Import") => (*can_import, Answer::Import, None),
        (Message::Offer { .. }, _) => {
            let hover = "\"Import from text files…\" in the settings offers them again.";
            (true, Answer::Decline, Some(hover))
        }
        (Message::Notice { of, place, .. }, _) => (true, Answer::Dismiss(*of, *place), None),
        (Message::Busy(_), _) => return None,
    };
    // The one that does something stands out.
    let button = Button::new(name).selected(answer == Answer::Import);
    let mut response = ui.add_enabled(enabled, button);
    if let Some(hover) = hover {
        response = response.on_hover_text(hover);
    }
    response.clicked().then_some(answer)
}

/// How wide a button with these words is.
fn button_width(ui: &Ui, text: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    galley.size().x.ceil() + 2.0 * ui.spacing().button_padding.x
}

#[cfg(test)]
mod tests;
