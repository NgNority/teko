//! A window in the middle of the app's window, over the dimmed rest of it, as
//! for the settings. Its cross, Esc or a click outside closes it.

use eframe::egui::{self, Align, Color32, Event, Id, Layout, Rect, RichText, Ui, Vec2, pos2, vec2};

use crate::icons::{Icon, IconButton};

/// How dark what is behind goes.
const DIM: u8 = 140;

pub struct Dialog {
    pub id: &'static str,
    pub title: &'static str,
    /// What the cross is called.
    pub close: &'static str,
    /// The size, where the app's window has room for it.
    pub size: Vec2,
}

impl Dialog {
    /// Draws the window. `buttons` go left of the cross, from the right, and
    /// `contents` gets all the room under the title. Returns whether to close.
    pub fn show(
        self,
        ctx: &egui::Context,
        buttons: impl FnOnce(&mut Ui),
        contents: impl FnOnce(&mut Ui, Rect),
    ) -> bool {
        let screen = ctx.content_rect().size();
        let size = vec2(
            self.size.x.min(screen.x * 0.94),
            self.size.y.min(screen.y * 0.9),
        );
        let style = ctx.global_style();
        let frame = egui::Frame::popup(&style)
            .inner_margin(0.0)
            .corner_radius(12);
        let mut close = false;
        let modal = egui::Modal::new(Id::unique(self.id))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(DIM))
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                let whole = Rect::from_min_size(ui.cursor().min, size);
                ui.spacing_mut().item_spacing.y = 0.0;
                close = self.title_row(ui, buttons);
                ui.spacing_mut().item_spacing.y = ctx.global_style().spacing.item_spacing.y;

                let top = ui.cursor().top();
                let line = ui.visuals().widgets.noninteractive.bg_stroke;
                ui.painter().hline(whole.x_range(), top, line);
                contents(ui, Rect::from_min_max(pos2(whole.left(), top), whole.max));
            });
        // Esc closes a list that is open before it closes this.
        close || modal.should_close()
    }

    /// The top of the window. Returns whether the cross was pressed.
    fn title_row(&self, ui: &mut Ui, buttons: impl FnOnce(&mut Ui)) -> bool {
        let mut close = false;
        ui.add_space(8.0);
        let row = vec2(ui.available_width(), 28.0);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            let button = IconButton {
                icon: Icon::Close,
                name: self.close,
                size: vec2(32.0, 28.0),
                icon_size: 14.0,
                selected: false,
                frame: false,
            };
            close = button.show(ui).clicked();
            buttons(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(18.0);
                heading(ui, self.title);
            });
        });
        ui.add_space(8.0);
        close
    }
}

/// The title of a window, or of a part of one.
pub fn heading(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).size(15.0);
    ui.label(text.color(ui.visuals().strong_text_color()));
}

/// Call when such a window opens: no menu or list of suggestions stays open
/// behind it, and no field goes on being typed in.
pub fn take_over(ctx: &egui::Context) {
    egui::Popup::close_all(ctx);
    ctx.memory_mut(|memory| {
        if let Some(focused) = memory.focused() {
            memory.surrender_focus(focused);
        }
    });
    ctx.request_repaint();
}

/// Call once the window has had the keys: none, and no typed text, are left for
/// anything behind it.
pub fn swallow_keys(ctx: &egui::Context) {
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                Event::Key { pressed: true, .. }
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Copy
                    | Event::Cut
            )
        });
    });
}
