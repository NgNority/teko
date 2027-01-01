//! A video in the viewer: playing it, and the bar over its bottom to pause it,
//! go to another place in it and silence it. The bar shows while the pointer
//! moves, and while the video is paused.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Layout, Rect, Sense, Slider, Stroke, StrokeKind, UiBuilder, Vec2, WidgetInfo,
    pos2, vec2,
};

use super::{INSET, Viewer};
use crate::full::Decoded;
use crate::icons::{Icon, IconButton};
use crate::video::session::Session;

const HEIGHT: f32 = 40.0;
const WIDEST: f32 = 560.0;
/// How long the bar stays after the pointer last moved.
const LINGER: Duration = Duration::from_millis(2500);
const FILL: Color32 = Color32::from_gray(0x20);
const EDGE: Color32 = Color32::from_gray(0x3c);

impl Viewer {
    /// Whether the file on screen is a video that can be played.
    pub(super) fn is_video(&self) -> bool {
        matches!(self.decoded.get(&self.index), Some(Decoded::Video(_)))
    }

    /// Moves the video on, and returns its texture once it has a picture.
    pub(super) fn play_video(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
    ) -> Option<egui::TextureId> {
        let Some(Decoded::Video(info)) = self.decoded.get(&self.index) else {
            return None;
        };
        let video = self.video.get_or_insert_with(|| {
            let file = self.files[self.index].clone();
            Session::start(file, *info, self.muted, self.looping, ctx.clone())
        });
        match video.update(now) {
            Ok(texture) => texture,
            Err(error) => {
                self.video = None;
                self.decoded
                    .insert(self.index, Decoded::Failed(error.to_string()));
                ctx.request_repaint();
                None
            }
        }
    }

    pub(super) fn pause_or_play(&mut self) {
        if let Some(video) = &mut self.video {
            video.toggle_pause(Instant::now());
        }
    }

    /// Whether videos are silent, which the window keeps for the next time.
    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(video) = &self.video {
            video.set_muted(muted);
        }
    }

    /// Makes videos go round, or stop at their end. The window keeps the
    /// setting, and says what it is before each frame.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        if let Some(video) = &mut self.video {
            video.set_looping(looping, Instant::now());
        }
    }

    /// Where the bar is over `area`, while it is shown.
    pub(super) fn controls_rect(&mut self, ctx: &egui::Context, area: Rect) -> Option<Rect> {
        let video = self.video.as_ref()?;
        let width = WIDEST.min(area.width() - 2.0 * INSET);
        let size = vec2(width.max(0.0), HEIGHT);
        let corner = pos2(
            area.center().x - size.x / 2.0,
            area.bottom() - INSET - HEIGHT,
        );
        let rect = Rect::from_min_size(corner.round(), size);
        let (now, moved, held, over) = ctx.input(|input| {
            let pointer = &input.pointer;
            (
                input.time,
                pointer.delta() != Vec2::ZERO || pointer.any_pressed(),
                pointer.any_down(),
                pointer.hover_pos().is_some_and(|at| rect.contains(at)),
            )
        });
        if moved
            && ctx
                .input(|input| input.pointer.hover_pos())
                .is_some_and(|at| area.contains(at))
        {
            self.stirred = Some(now);
        }
        let left = self
            .stirred
            .map(|stirred| LINGER.as_secs_f64() - (now - stirred))
            .filter(|&left| left > 0.0);
        if let Some(left) = left {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
        // Not taken away from under a hand that is dragging the slider.
        let shown = video.paused() || left.is_some() || over || (held && self.controls_shown);
        self.controls_shown = shown;
        shown.then_some(rect)
    }

    /// Draws the bar in `rect`.
    pub(super) fn controls(&mut self, ui: &mut egui::Ui, rect: Rect) {
        // Or a drag or a double click on it would reach the picture beneath.
        ui.interact(
            rect,
            ui.scope_id().with("video controls"),
            Sense::click_and_drag(),
        );
        ui.painter()
            .rect(rect, 8.0, FILL, Stroke::new(1.0, EDGE), StrokeKind::Inside);
        let Some(video) = &mut self.video else { return };
        let now = Instant::now();
        let inner = rect.shrink2(vec2(6.0, 4.0));
        let builder = UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(egui::Align::Center));
        let mut toggle = false;
        let mut mute = false;
        ui.scope_builder(builder, |ui| {
            let button = |icon, name| IconButton {
                icon,
                name,
                size: Vec2::splat(30.0),
                icon_size: 16.0,
                selected: false,
                frame: false,
            };
            let (icon, name) = if video.paused() {
                (Icon::Play, "Play")
            } else {
                (Icon::Pause, "Pause")
            };
            toggle = button(icon, name)
                .show_hovering(ui, &format!("{name} (Space)"))
                .clicked();
            let length = video.duration();
            let place = video.position(now);
            ui.label(written(place));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, name) = if self.muted {
                    (Icon::Muted, "Turn sound on")
                } else {
                    (Icon::Sound, "Mute")
                };
                mute = button(icon, name)
                    .show_hovering(ui, &format!("{name} (M)"))
                    .clicked();
                let Some(length) = length else { return };
                ui.label(written(length));
                let mut seconds = place.as_secs_f64();
                ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(0.0);
                let slider = Slider::new(&mut seconds, 0.0..=length.as_secs_f64())
                    .show_value(false)
                    .trailing_fill(true);
                let response = ui.add(slider);
                response.widget_info(|| WidgetInfo::slider(true, seconds, "Place in the video"));
                if response.changed() {
                    video.seek(Duration::from_secs_f64(seconds.max(0.0)));
                }
            });
        });
        if toggle {
            video.toggle_pause(now);
        }
        if mute {
            self.set_muted(!self.muted);
        }
    }
}

/// `m:ss`, or `h:mm:ss` from an hour up.
fn written(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_as_players_do() {
        let written = [0, 9, 75, 3600 + 62].map(|s| written(Duration::from_secs(s)));
        assert_eq!(written, ["0:00", "0:09", "1:15", "1:01:02"]);
    }
}
