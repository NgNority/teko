//! How wide the panels at the sides are. Each is as wide as it was dragged to,
//! as long as that leaves the grid some room. In a window too narrow for that
//! they give up width, down to their narrowest, and take it back when the window
//! is wider again.

use eframe::egui::{self, IdSalt, PanelState, Pos2, Rect, vec2};

/// The width the panels leave between them, where they can: one thumbnail of
/// the size the app starts with, and what is around it.
const GRID: f32 = 160.0;

#[derive(Clone, Copy)]
pub enum Side {
    Sidebar,
    Tags,
}

struct Kind {
    /// What egui knows the panel by.
    name: &'static str,
    width: f32,
    narrowest: f32,
    widest: f32,
}

/// In the order of [`Side`].
const KINDS: [Kind; 2] = [
    Kind {
        name: "sidebar",
        width: 220.0,
        narrowest: 170.0,
        widest: 420.0,
    },
    Kind {
        name: "details",
        width: 260.0,
        narrowest: 200.0,
        widest: 480.0,
    },
];

#[cfg(test)]
impl Side {
    /// The width its panel starts with.
    pub fn starting(self) -> f32 {
        KINDS[self as usize].width
    }

    pub fn narrowest(self) -> f32 {
        KINDS[self as usize].narrowest
    }
}

pub struct Panels {
    /// What each was dragged to, or starts with.
    wanted: [f32; 2],
    /// What each gets in this frame, and `None` for one that is not there.
    given: [Option<f32>; 2],
    /// The width of the window.
    room: f32,
    held: Option<Held>,
}

/// The width a panel keeps after the other one was dragged, so that it does not
/// move as that one does. It lasts while the window stays as wide as it was.
#[derive(Clone, Copy)]
struct Held {
    side: usize,
    width: f32,
    room: f32,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            wanted: KINDS.map(|kind| kind.width),
            given: [None; 2],
            room: f32::INFINITY,
            held: None,
        }
    }
}

impl Panels {
    /// Shares out `room`, the width of the window, between the panels that are
    /// `open`, in the order of [`Side`]. Call before drawing them.
    pub fn lay_out(&mut self, room: f32, open: [bool; 2]) {
        self.room = room;
        self.held = self.held.filter(|held| held.room == room);
        // Alone, a panel has no other to stay out of the way of.
        let held = self.held.filter(|_| open == [true; 2]);
        let want = |i: usize| match held {
            Some(held) if held.side == i => held.width,
            _ => self.wanted[i],
        };
        let open = |side: usize| open[side].then_some(side);
        let sides = [open(0), open(1)];
        let wanted: f32 = sides.iter().flatten().map(|&i| want(i)).sum();
        let spare = |i: usize| want(i) - KINDS[i].narrowest;
        let spares: f32 = sides.iter().flatten().map(|&i| spare(i)).sum();
        // Each gives up its share of what it has over its narrowest.
        let short = (wanted + GRID - room).clamp(0.0, spares);
        let share = if spares > 0.0 { short / spares } else { 0.0 };
        self.given = sides.map(|side| side.map(|i| want(i) - spare(i) * share));
    }

    /// Draws the panel of `side` at the width it was given.
    pub fn show<R>(
        &mut self,
        ui: &mut egui::Ui,
        side: Side,
        frame: Option<egui::Frame>,
        contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let this = side as usize;
        let other = 1 - this;
        let kind = &KINDS[this];
        let given = self.given[this].unwrap_or(self.wanted[this]);
        // It can be dragged no further than to leave the grid its room.
        let free = self.room - GRID - self.given[other].unwrap_or(0.0);
        let widest = free.clamp(given, kind.widest.max(given));

        // The ids egui gives a panel and the edge it is resized by.
        let id = ui.scope_id().with_salt(IdSalt::new(kind.name));
        let dragged = ui
            .ctx()
            .read_response(id.with("__resize"))
            .is_some_and(|edge| edge.dragged() || edge.drag_stopped());
        // egui remembers one width for a panel. It is told this frame's.
        let outer_rect = Rect::from_min_size(Pos2::ZERO, vec2(given, 0.0));
        ui.data_mut(|data| data.insert_persisted(id, PanelState { outer_rect }));

        let panel = match side {
            Side::Sidebar => egui::Panel::left(kind.name),
            Side::Tags => egui::Panel::right(kind.name),
        };
        let mut panel = panel.resizable(true).size_range(kind.narrowest..=widest);
        if let Some(frame) = frame {
            panel = panel.frame(frame);
        }
        let shown = panel.show(ui, contents);
        if dragged {
            self.wanted[this] = shown.response.rect.width();
            // The other stays as it is seen, or it would move as this one is
            // dragged.
            self.held = self.given[other].map(|width| Held {
                side: other,
                width,
                room: self.room,
            });
        }
        shown.inner
    }
}

#[cfg(test)]
mod tests;
