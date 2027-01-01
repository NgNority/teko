//! The app's icons, drawn as lines so that they are sharp at any size and take
//! the colour of the control around them. No font or image is loaded for them.

use std::f32::consts::{FRAC_PI_2, PI};

use eframe::egui::{
    self, Color32, Painter, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, vec2,
};

/// The side of the square that the icons are drawn on.
const GRID: f32 = 16.0;
/// The width of their lines on that square.
const LINE: f32 = 1.4;
/// The straight pieces that a quarter of a circle is drawn with.
const QUARTER: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Settings,
    Close,
    /// Shows or hides the panel at the left.
    Sidebar,
    /// Shows or hides the panel at the right.
    TagsPanel,
    Bookmark,
    /// Stands in front of the search box.
    Search,
    /// The direction of the order: rising or falling.
    Up,
    Down,
    /// The ends of the thumbnail size slider.
    SmallCells,
    LargeCell,
    Undo,
    Redo,
    Back,
    Previous,
    Next,
    Download,
    /// Something that is there already.
    Check,
    /// The key that sends off what is in a box.
    Enter,
    Play,
    Pause,
    /// A speaker, heard and not.
    Sound,
    Muted,
}

impl Icon {
    /// Draws the icon in the middle of `rect`, `size` across.
    pub fn paint(self, painter: &Painter, rect: Rect, size: f32, colour: Color32) {
        let scale = size / GRID;
        let corner = rect.center() - Vec2::splat(size / 2.0);
        let at = |x: f32, y: f32| corner + vec2(x, y) * scale;
        // Thinner than a point, a line looks faint.
        let stroke = Stroke::new((LINE * scale).max(1.0), colour);
        let line = |points: &[(f32, f32)]| {
            let points = points.iter().map(|&(x, y)| at(x, y)).collect();
            painter.add(Shape::line(points, stroke));
        };
        match self {
            Self::Settings => {
                painter.circle_stroke(at(8.0, 8.0), 2.1 * scale, stroke);
                painter.circle_stroke(at(8.0, 8.0), 4.4 * scale, stroke);
                for tooth in 0..8 {
                    let (sin, cos) = (tooth as f32 * PI / 4.0).sin_cos();
                    let out = |radius: f32| (8.0 + radius * cos, 8.0 + radius * sin);
                    line(&[out(4.5), out(6.5)]);
                }
            }
            Self::Close => {
                line(&[(4.0, 4.0), (12.0, 12.0)]);
                line(&[(12.0, 4.0), (4.0, 12.0)]);
            }
            Self::Sidebar | Self::TagsPanel => {
                let frame = Rect::from_min_max(at(1.7, 2.7), at(14.3, 13.3));
                painter.rect_stroke(frame, 2.0 * scale, stroke, StrokeKind::Middle);
                let (divide, ticks) = match self {
                    Self::Sidebar => (6.0, 3.5),
                    _ => (10.0, 11.8),
                };
                line(&[(divide, 2.7), (divide, 13.3)]);
                line(&[(ticks, 5.5), (ticks + 0.8, 5.5)]);
                line(&[(ticks, 8.0), (ticks + 0.8, 8.0)]);
            }
            Self::Bookmark => {
                let points = [
                    (4.0, 2.2),
                    (12.0, 2.2),
                    (12.0, 13.8),
                    (8.0, 10.6),
                    (4.0, 13.8),
                ];
                let points = points.iter().map(|&(x, y)| at(x, y)).collect();
                painter.add(Shape::closed_line(points, stroke));
            }
            Self::Search => {
                painter.circle_stroke(at(7.0, 7.0), 4.3 * scale, stroke);
                line(&[(10.3, 10.3), (14.0, 14.0)]);
            }
            Self::Up | Self::Down => {
                // Down is up upside down.
                let turn = |y: f32| if self == Self::Up { y } else { GRID - y };
                line(&[(8.0, turn(13.5)), (8.0, turn(2.5))]);
                line(&[(4.0, turn(6.5)), (8.0, turn(2.5)), (12.0, turn(6.5))]);
            }
            Self::SmallCells => {
                for x in [2.0, 6.5, 11.0] {
                    for y in [2.0, 6.5, 11.0] {
                        let cell = Rect::from_min_max(at(x, y), at(x + 3.0, y + 3.0));
                        painter.rect_stroke(cell, 0.0, stroke, StrokeKind::Middle);
                    }
                }
            }
            Self::LargeCell => {
                let cell = Rect::from_min_max(at(2.0, 2.0), at(14.0, 14.0));
                painter.rect_stroke(cell, 1.5 * scale, stroke, StrokeKind::Middle);
            }
            Self::Undo | Self::Redo => {
                // Redo is undo in a mirror.
                let turn = |x: f32| if self == Self::Undo { x } else { GRID - x };
                line(&[(turn(5.5), 3.0), (turn(2.5), 6.0), (turn(5.5), 9.0)]);
                let mut tail = vec![at(turn(2.5), 6.0)];
                tail.extend(half_circle(9.5, 10.0, 4.0).map(|(x, y)| at(turn(x), y)));
                tail.push(at(turn(6.0), 14.0));
                painter.add(Shape::line(tail, stroke));
            }
            Self::Back => line(&[(9.5, 3.0), (4.5, 8.0), (9.5, 13.0)]),
            Self::Previous => line(&[(10.0, 2.5), (4.5, 8.0), (10.0, 13.5)]),
            Self::Next => line(&[(6.0, 2.5), (11.5, 8.0), (6.0, 13.5)]),
            Self::Download => {
                line(&[(8.0, 2.5), (8.0, 10.0)]);
                line(&[(4.8, 7.0), (8.0, 10.2), (11.2, 7.0)]);
                line(&[(3.0, 13.3), (13.0, 13.3)]);
            }
            Self::Check => line(&[(3.5, 8.5), (6.5, 11.5), (12.5, 4.5)]),
            Self::Play => {
                let points = vec![at(5.0, 3.0), at(13.0, 8.0), at(5.0, 13.0)];
                painter.add(Shape::convex_polygon(points, colour, stroke));
            }
            Self::Pause => {
                for x in [4.0, 9.5] {
                    let bar = Rect::from_min_max(at(x, 3.0), at(x + 2.5, 13.0));
                    painter.rect_filled(bar, 0.5 * scale, colour);
                }
            }
            Self::Sound | Self::Muted => {
                let speaker = [
                    (2.0, 6.0),
                    (4.5, 6.0),
                    (8.0, 3.0),
                    (8.0, 13.0),
                    (4.5, 10.0),
                    (2.0, 10.0),
                ];
                let speaker = speaker.iter().map(|&(x, y)| at(x, y)).collect();
                painter.add(Shape::closed_line(speaker, stroke));
                if self == Self::Sound {
                    line(&[(10.5, 5.8), (11.6, 8.0), (10.5, 10.2)]);
                    line(&[(12.4, 4.2), (14.2, 8.0), (12.4, 11.8)]);
                } else {
                    line(&[(10.3, 6.0), (14.3, 10.0)]);
                    line(&[(14.3, 6.0), (10.3, 10.0)]);
                }
            }
            Self::Enter => {
                // Down the right side, round the corner and back to the left.
                let mut tail = vec![at(13.0, 3.5)];
                tail.extend(quarter_circle(11.0, 7.5, 2.0).map(|(x, y)| at(x, y)));
                tail.push(at(3.0, 9.5));
                painter.add(Shape::line(tail, stroke));
                line(&[(6.0, 6.5), (3.0, 9.5), (6.0, 12.5)]);
            }
        }
    }
}

/// The bottom right quarter of a circle, from its right to its bottom.
fn quarter_circle(x: f32, y: f32, radius: f32) -> impl Iterator<Item = (f32, f32)> {
    (0..=QUARTER).map(move |step| {
        let angle = step as f32 / QUARTER as f32 * FRAC_PI_2;
        (x + radius * angle.cos(), y + radius * angle.sin())
    })
}

/// The right half of a circle, from its top to its bottom.
fn half_circle(x: f32, y: f32, radius: f32) -> impl Iterator<Item = (f32, f32)> {
    (0..=2 * QUARTER).map(move |step| {
        let angle = step as f32 / QUARTER as f32 * FRAC_PI_2 - FRAC_PI_2;
        (x + radius * angle.cos(), y + radius * angle.sin())
    })
}

/// A button with only an icon. `name` says what it does, on hovering over it
/// and to a screen reader.
pub struct IconButton {
    pub icon: Icon,
    pub name: &'static str,
    /// The size of the button.
    pub size: Vec2,
    /// How far across the icon in it is.
    pub icon_size: f32,
    /// What it opens or shows is open or shown.
    pub selected: bool,
    /// Whether its background shows while the pointer is elsewhere.
    pub frame: bool,
}

impl IconButton {
    pub fn show(self, ui: &mut Ui) -> Response {
        let name = self.name;
        self.show_hovering(ui, name)
    }

    /// The same, with `hover` said on pointing at it instead of the name.
    pub fn show_hovering(self, ui: &mut Ui, hover: &str) -> Response {
        let button = egui::Button::new("")
            .min_size(self.size)
            .selected(self.selected)
            .frame_when_inactive(self.frame || self.selected)
            .sense(Sense::click());
        let response = ui.add(button);
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, self.name));
        if ui.is_rect_visible(response.rect) {
            let visuals = ui.style().interact_selectable(&response, self.selected);
            let colour = visuals.fg_stroke.color;
            self.icon
                .paint(ui.painter(), response.rect, self.icon_size, colour);
        }
        response.on_hover_text(hover)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::pos2;

    use super::*;

    #[test]
    fn every_icon_draws_within_its_square() {
        let ctx = egui::Context::default();
        let square = Rect::from_min_size(pos2(100.0, 100.0), Vec2::splat(32.0));
        for icon in [
            Icon::Settings,
            Icon::Close,
            Icon::Sidebar,
            Icon::TagsPanel,
            Icon::Bookmark,
            Icon::Search,
            Icon::Up,
            Icon::Down,
            Icon::SmallCells,
            Icon::LargeCell,
            Icon::Undo,
            Icon::Redo,
            Icon::Back,
            Icon::Previous,
            Icon::Next,
            Icon::Download,
            Icon::Check,
            Icon::Enter,
            Icon::Play,
            Icon::Pause,
            Icon::Sound,
            Icon::Muted,
        ] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icon.paint(ui.painter(), square, 32.0, Color32::WHITE);
            });
            output.textures_delta.clear();
            let drawn = output
                .shapes
                .iter()
                .map(|clipped| clipped.shape.visual_bounding_rect())
                .fold(Rect::NOTHING, Rect::union);
            assert!(drawn.is_positive(), "{icon:?} drew nothing");
            assert!(square.expand(2.0).contains_rect(drawn), "{icon:?} {drawn}");
        }
    }
}
