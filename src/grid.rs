//! A scrolling grid of one cell per file that only draws the rows on screen.

use std::ops::Range;
use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, Rect, pos2, vec2};

use crate::thumbnails::{Picture, View};

/// Range of the cell size setting, in points. The smallest size fits more than
/// 100 cells even in the smallest window.
pub const CELL_SIZES: std::ops::RangeInclusive<f32> = 32.0..=320.0;
const DEFAULT_CELL: f32 = 128.0;
const GAP: f32 = 4.0;
/// Below this size a file name is unreadable, so cells are left blank.
const SMALLEST_NAMED_CELL: f32 = 64.0;

/// The size of the grid as last drawn, for scrolling it from outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub columns: usize,
    pub rows: usize,
    /// Distance from the top of one row to the top of the next.
    pub pitch: f32,
    /// Height of the part of the window that shows the grid.
    pub view_height: f32,
}

impl Extent {
    pub fn offset_of_row(&self, row: usize) -> f32 {
        (row as f32 * self.pitch).min(self.max_offset())
    }

    /// The scroll offset that shows the last row at the bottom.
    pub fn max_offset(&self) -> f32 {
        (self.rows as f32 * self.pitch - GAP - self.view_height).max(0.0)
    }
}

/// Where the cells go, for a given width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    count: usize,
    columns: usize,
    cell: f32,
}

impl Layout {
    fn new(count: usize, width: f32, cell: f32) -> Self {
        // A float to integer cast saturates, so a negative width gives 0.
        let columns = (((width + GAP) / (cell + GAP)).floor() as usize).max(1);
        Self {
            count,
            columns,
            cell,
        }
    }

    /// Distance from the top of one row to the top of the next.
    fn pitch(&self) -> f32 {
        self.cell + GAP
    }

    fn rows(&self) -> usize {
        self.count.div_ceil(self.columns)
    }

    fn height(&self) -> f32 {
        (self.rows() as f32 * self.pitch() - GAP).max(0.0)
    }

    /// The rows that show between `top` and `bottom`, measured from the top of
    /// the grid.
    fn visible_rows(&self, top: f32, bottom: f32) -> Range<usize> {
        let first = (top / self.pitch()).floor() as usize;
        let end = (bottom / self.pitch()).ceil() as usize;
        first.min(self.rows())..end.min(self.rows())
    }

    fn items(&self, row: usize) -> Range<usize> {
        let start = row * self.columns;
        start..(start + self.columns).min(self.count)
    }
}

/// Scroll position and cell size of the grid, kept between frames.
pub struct Grid {
    pub cell: f32,
    /// First file of the top row when the user last scrolled. A change of
    /// layout scrolls back to it, so resizing does not lose your place.
    anchor: usize,
    offset: f32,
    layout: Option<Layout>,
    view_height: f32,
    /// Set for one frame by [`Grid::drive_to`].
    driven: Option<f32>,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            cell: DEFAULT_CELL,
            anchor: 0,
            offset: 0.0,
            layout: None,
            view_height: 0.0,
            driven: None,
        }
    }
}

impl Grid {
    /// `None` until the grid has been drawn.
    pub fn extent(&self) -> Option<Extent> {
        self.layout.map(|layout| Extent {
            columns: layout.columns,
            rows: layout.rows(),
            pitch: layout.pitch(),
            view_height: self.view_height,
        })
    }

    /// Puts the grid at `offset` in the next frame drawn, and ignores the
    /// mouse and trackpad for that frame.
    pub fn drive_to(&mut self, offset: f32) {
        self.driven = Some(offset);
    }

    /// Draws the files with what `picture` has for each, and returns which
    /// are on screen.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        files: &[PathBuf],
        picture: impl Fn(usize) -> Picture,
    ) -> View {
        // A scroll bar with its own space never covers the last column.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        let layout = Layout::new(files.len(), width, self.cell);
        let reflowed = self.layout != Some(layout);
        self.layout = Some(layout);
        self.view_height = ui.available_height();
        if reflowed {
            // egui springs an offset that is past the end of the previous
            // frame's content back to that end. A taller layout needs it to
            // stay where it is put.
            ui.spacing_mut().scroll.kinetic.rubber_band = false;
        }

        let mut area = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        if let Some(offset) = self.driven.take() {
            area = area
                .scroll_source(egui::scroll_area::ScrollSource::NONE)
                .vertical_scroll_offset(offset);
        } else if reflowed {
            let row = self.anchor / layout.columns;
            let lowest = (layout.height() - self.view_height).max(0.0);
            area = area.vertical_scroll_offset((row as f32 * layout.pitch()).min(lowest));
        }

        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_height(layout.height());
            draw(ui, layout, viewport, files, &picture)
        });

        let offset = output.state.clamped_offset().y;
        if !reflowed && offset != self.offset {
            self.anchor = (offset / layout.pitch()) as usize * layout.columns;
        }
        self.offset = offset;
        let (visible, hovered) = output.inner;
        View {
            visible,
            hovered,
            columns: layout.columns,
            cell_pixels: layout.cell * ui.ctx().pixels_per_point(),
        }
    }
}

/// Draws the cells that fall inside `viewport`, and nothing else. Returns the
/// files they show, and the one under the pointer.
fn draw(
    ui: &egui::Ui,
    layout: Layout,
    viewport: Rect,
    files: &[PathBuf],
    picture: &impl Fn(usize) -> Picture,
) -> (Range<usize>, Option<usize>) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let font = egui::FontId::proportional(11.0);
    let used = layout.columns as f32 * layout.pitch() - GAP;
    let margin = ((ui.max_rect().width() - used) / 2.0).max(0.0).floor();
    let origin = ui.max_rect().min + vec2(margin, 0.0);

    let rows = layout.visible_rows(viewport.min.y, viewport.max.y);
    let visible = (rows.start * layout.columns).min(layout.count)
        ..(rows.end * layout.columns).min(layout.count);
    // All the pictures are painted after all the backgrounds and names. Shapes
    // that use the same texture are drawn together, so this keeps the number
    // of draw calls near the number of pictures.
    let mut pictures = Vec::with_capacity(visible.len());
    // Not the pointer resting over the bars around the grid.
    let pointer = ui
        .input(|input| input.pointer.hover_pos())
        .filter(|&at| ui.clip_rect().contains(at));
    let mut hovered = None;
    for row in rows {
        let y = origin.y + row as f32 * layout.pitch();
        for (column, index) in layout.items(row).enumerate() {
            let x = origin.x + column as f32 * layout.pitch();
            let rect = Rect::from_min_size(pos2(x, y), vec2(layout.cell, layout.cell));
            painter.rect_filled(rect, 4.0, visuals.faint_bg_color);
            if pointer.is_some_and(|at| rect.contains(at)) {
                hovered = Some(index);
            }

            let colour = match picture(index) {
                Picture::Ready(shown) => {
                    pictures.push((shown, fit(shown.size, rect)));
                    continue;
                }
                Picture::Loading => visuals.text_color(),
                Picture::Broken => visuals.error_fg_color,
            };
            if layout.cell >= SMALLEST_NAMED_CELL {
                let name = files[index].file_name().unwrap_or_default();
                let mut job = egui::text::LayoutJob::simple_singleline(
                    name.to_string_lossy().into_owned(),
                    font.clone(),
                    colour,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(layout.cell - 8.0);
                let galley = painter.layout_job(job);
                let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
                painter.galley(at.min, galley, colour);
            }
        }
    }
    for (shown, rect) in pictures {
        painter.image(shown.texture, rect, shown.uv, Color32::WHITE);
    }
    (visible, hovered)
}

/// The largest rectangle with the proportions of `size` in the middle of
/// `cell`.
fn fit(size: egui::Vec2, cell: Rect) -> Rect {
    let scale = (cell.width() / size.x).min(cell.height() / size.y);
    Rect::from_center_size(cell.center(), size * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_follow_the_width() {
        assert_eq!(Layout::new(10, 396.0, 96.0).columns, 4);
        assert_eq!(Layout::new(10, 395.0, 96.0).columns, 3);
        assert_eq!(Layout::new(10, 20.0, 96.0).columns, 1);
        assert_eq!(Layout::new(10, -5.0, 96.0).columns, 1);
    }

    #[test]
    fn the_last_row_holds_the_remainder() {
        let layout = Layout::new(10, 396.0, 96.0);
        assert_eq!(layout.rows(), 3);
        assert_eq!(layout.items(2), 8..10);
        assert_eq!(layout.height(), 296.0);
    }

    #[test]
    fn only_rows_on_screen_are_visible() {
        let layout = Layout::new(10_000, 396.0, 96.0);
        assert_eq!(layout.visible_rows(0.0, 300.0), 0..3);
        assert_eq!(layout.visible_rows(250.0, 550.0), 2..6);
        assert_eq!(layout.visible_rows(1e9, 2e9), 2500..2500);
        assert_eq!(Layout::new(0, 396.0, 96.0).visible_rows(0.0, 300.0), 0..0);
    }

    #[test]
    fn pictures_keep_their_proportions() {
        let cell = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 100.0));
        let wide = fit(vec2(256.0, 128.0), cell);
        assert_eq!(
            wide,
            Rect::from_min_size(pos2(10.0, 45.0), vec2(100.0, 50.0))
        );
        // A small picture fills the cell too.
        let tall = fit(vec2(10.0, 40.0), cell);
        assert_eq!(
            tall,
            Rect::from_min_size(pos2(47.5, 20.0), vec2(25.0, 100.0))
        );
    }

    #[test]
    fn a_hundred_cells_fit_in_the_smallest_window() {
        // The smallest window is 480 x 320, less the top bar and scroll bar.
        let layout = Layout::new(1_000, 460.0, *CELL_SIZES.start());
        let rows = layout.visible_rows(0.0, 290.0);
        assert!(rows.len() * layout.columns >= 100);
    }

    /// Runs one frame of the grid without a window, and returns the names it
    /// drew.
    fn frame(ctx: &egui::Context, grid: &mut Grid, files: &[PathBuf], width: f32) -> Vec<String> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            grid.show(ui, files, |_| Picture::Loading);
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn files(count: usize) -> Vec<PathBuf> {
        (0..count)
            .map(|i| PathBuf::from(format!("{i:06}.png")))
            .collect()
    }

    #[test]
    fn work_per_frame_does_not_grow_with_the_number_of_files() {
        let drawn = |count| {
            let ctx = egui::Context::default();
            let mut grid = Grid::default();
            let files = files(count);
            frame(&ctx, &mut grid, &files, 800.0);
            frame(&ctx, &mut grid, &files, 800.0).len()
        };
        let small = drawn(1_000);
        assert!(small > 0 && small < 100);
        assert_eq!(drawn(100_000), small);
    }

    #[test]
    fn the_grid_can_be_driven_to_any_offset() {
        let ctx = egui::Context::default();
        let mut grid = Grid::default();
        let files = files(10_000);
        frame(&ctx, &mut grid, &files, 800.0);
        let extent = grid.extent().unwrap();
        for (row, name) in [
            (500, 500 * extent.columns),
            (0, 0),
            (100, 100 * extent.columns),
        ] {
            grid.drive_to(extent.offset_of_row(row));
            let drawn = frame(&ctx, &mut grid, &files, 800.0);
            assert_eq!(drawn.first(), Some(&format!("{name:06}.png")));
        }
        grid.drive_to(extent.max_offset());
        let drawn = frame(&ctx, &mut grid, &files, 800.0);
        assert_eq!(drawn.last().map(String::as_str), Some("009999.png"));
    }

    #[test]
    fn resizing_keeps_your_place() {
        // The end of the list is the hard case, because a narrower window
        // scrolls further than the previous layout reached.
        for anchor in [5_000, 9_999] {
            let ctx = egui::Context::default();
            let mut grid = Grid {
                anchor,
                ..Default::default()
            };
            let files = files(10_000);
            let name = format!("{anchor:06}.png");
            for width in [800.0, 500.0, 1300.0, 200.0, 800.0] {
                for _ in 0..3 {
                    let drawn = frame(&ctx, &mut grid, &files, width);
                    assert!(
                        drawn.contains(&name),
                        "{name} lost at width {width}: {:?}..{:?}",
                        drawn.first(),
                        drawn.last()
                    );
                }
            }
        }
    }
}
