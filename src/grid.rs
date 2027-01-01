//! A scrolling grid of one cell per file that only draws the rows on screen.

use std::ops::Range;
use std::path::PathBuf;

use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{
    self, Align2, Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};

use crate::picture_menu;
use crate::selection::{Direction, Selection, step};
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
        // In a grid narrower than a cell, the pictures are shown smaller, so
        // that they are seen whole.
        let cell = cell.min(width.max(*CELL_SIZES.start()));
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

    /// The file whose cell is at `point`, measured from the top left of the
    /// first cell.
    fn cell_at(&self, point: Pos2) -> Option<usize> {
        if point.x < 0.0 || point.y < 0.0 {
            return None;
        }
        let column = (point.x / self.pitch()) as usize;
        let row = (point.y / self.pitch()) as usize;
        let on_cell = point.x % self.pitch() <= self.cell && point.y % self.pitch() <= self.cell;
        let index = row * self.columns + column;
        (on_cell && column < self.columns && index < self.count).then_some(index)
    }

    /// The scroll offset nearest `offset` that shows the whole row of `index`
    /// in a view of this height.
    fn showing(&self, index: usize, offset: f32, view_height: f32) -> f32 {
        let top = (index / self.columns) as f32 * self.pitch();
        // A cell taller than the view shows its top.
        offset.max(top + self.cell - view_height).min(top)
    }
}

/// What the user did in the grid in one frame.
pub struct Shown {
    pub view: View,
    /// A file to open large.
    pub open: Option<usize>,
    /// A file that was right-clicked, and where.
    pub menu: Option<(usize, Pos2)>,
    /// The keys for copying what is selected were pressed.
    pub copy: bool,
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
    /// A file to scroll into view in the next frame.
    reveal: Option<usize>,
    /// Set after the grid was out of sight, to put it back where it was.
    restore: bool,
    /// An offset to go back to in the next frame.
    put_back: Option<f32>,
    /// The top left of the first cell, as last drawn.
    origin: Pos2,
    /// The part of the window that the grid was last drawn in.
    area: Rect,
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
            reveal: None,
            restore: false,
            put_back: None,
            origin: Pos2::ZERO,
            area: Rect::NOTHING,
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

    /// Call when the grid comes back after other things were shown in its
    /// place. It stays where it was, or scrolls just far enough to show
    /// `reveal`.
    pub fn restore(&mut self, reveal: Option<usize>) {
        self.restore = true;
        self.reveal = reveal;
    }

    /// How far down the grid is, or is about to be put.
    pub fn offset(&self) -> f32 {
        self.put_back.unwrap_or(self.offset)
    }

    /// Scrolls to `offset` in the next frame drawn, as on going back to a
    /// search.
    pub fn put_back(&mut self, offset: f32) {
        self.put_back = Some(offset);
        self.reveal = None;
    }

    /// Shows the first files again, as for a new search.
    pub fn scroll_to_top(&mut self) {
        self.anchor = 0;
        self.offset = 0.0;
        self.reveal = None;
        self.put_back = None;
        // The next frame scrolls there.
        self.restore = true;
    }

    /// The list of files changed. Keeps the place in it: `moved` says where
    /// each of the `before` files is now.
    pub fn relist(&mut self, before: usize, moved: impl Fn(usize) -> Option<usize>) {
        // At the top, stays at the top, where new files may appear.
        self.anchor = if self.offset > 0.0 {
            let anchor = self.anchor.min(before);
            (anchor..before)
                .find_map(&moved)
                .or_else(|| (0..anchor).rev().find_map(&moved))
                .unwrap_or(0)
        } else {
            0
        };
        self.reveal = None;
    }

    /// The file whose cell is at `at` in the window, as last drawn.
    fn file_at(&self, at: Pos2) -> Option<usize> {
        let layout = self.layout.filter(|_| self.area.contains(at))?;
        layout.cell_at((at - self.origin).to_pos2())
    }

    /// Selects for a right click at `at` in the window: a file that was not
    /// selected becomes the only one, and a selected one leaves the selection
    /// as it is. Returns the file there.
    pub fn right_click(&self, at: Pos2, selection: &mut Selection) -> Option<usize> {
        let index = self.file_at(at)?;
        if !selection.contains(index) {
            selection.only(index);
        }
        Some(index)
    }

    /// Draws the files with what `picture` has for each, changes `selection`
    /// as the mouse and keys ask, and returns which files are on screen.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        files: &[PathBuf],
        selection: &mut Selection,
        picture: impl Fn(usize) -> Picture,
    ) -> Shown {
        // A scroll bar with its own space never covers the last column.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        let layout = Layout::new(files.len(), width, self.cell);
        let reflowed = self.layout != Some(layout);
        self.layout = Some(layout);
        self.view_height = ui.available_height();
        let (mut open, copy) = self.keys(ui, layout, selection);
        if reflowed || self.put_back.is_some() {
            // egui springs an offset that is past the end of the previous
            // frame's content back to that end. A taller layout needs it to
            // stay where it is put.
            ui.spacing_mut().scroll.kinetic.rubber_band = false;
        }

        let mut area = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        let restore = std::mem::take(&mut self.restore);
        if let Some(offset) = self.driven.take() {
            area = area
                .scroll_source(egui::scroll_area::ScrollSource::NONE)
                .vertical_scroll_offset(offset);
        } else {
            let lowest = (layout.height() - self.view_height).max(0.0);
            let mut offset = if let Some(offset) = self.put_back.take() {
                self.anchor = (offset / layout.pitch()) as usize * layout.columns;
                Some(offset.min(lowest))
            } else if reflowed {
                let row = self.anchor / layout.columns;
                Some((row as f32 * layout.pitch()).min(lowest))
            } else {
                restore.then_some(self.offset)
            };
            if let Some(index) = self.reveal.take() {
                let from = offset.unwrap_or(self.offset);
                let to = layout.showing(index, from, self.view_height);
                if to != from {
                    offset = Some(to.clamp(0.0, lowest));
                }
            }
            if let Some(offset) = offset {
                area = area.vertical_scroll_offset(offset);
            }
        }

        let mut menu = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_height(layout.height());
            let used = layout.columns as f32 * layout.pitch() - GAP;
            let margin = ((ui.max_rect().width() - used) / 2.0).max(0.0).floor();
            let origin = ui.max_rect().min + vec2(margin, 0.0);
            // Not focusable, or the arrow keys would move the focus instead.
            let response = ui.interact(ui.clip_rect(), ui.scope_id().with("cells"), Sense::CLICK);
            (self.origin, self.area) = (origin, ui.clip_rect());
            let held = ui.input(|input| input.modifiers);
            // A Mac takes a click with Ctrl held for a right click.
            let control_click = picture_menu::control_held(ui.ctx());
            let primary = response.clicked_by(PointerButton::Primary);
            let secondary = response.secondary_clicked() || (primary && control_click);
            if (primary || secondary)
                && let Some(at) = response.interact_pointer_pos()
            {
                // Keys go to the grid again, not to a control in the top bar.
                ui.memory_mut(|memory| {
                    if let Some(focused) = memory.focused() {
                        memory.surrender_focus(focused);
                    }
                });
                if secondary {
                    menu = self.right_click(at, selection).map(|index| (index, at));
                }
            }
            if primary
                && !control_click
                && let Some(at) = response.interact_pointer_pos()
            {
                let (command, shift) = (held.command || held.ctrl, held.shift);
                match layout.cell_at((at - origin).to_pos2()) {
                    Some(index) if shift => selection.extend(index, command),
                    Some(index) if command => selection.toggle(index),
                    Some(index) => {
                        selection.only(index);
                        if response.double_clicked_by(PointerButton::Primary) {
                            open = Some(index);
                        }
                    }
                    None if !shift && !command => selection.clear(),
                    None => {}
                }
            }
            draw(ui, layout, origin, viewport, files, selection, &picture)
        });

        let offset = output.state.clamped_offset().y;
        if !reflowed && offset != self.offset {
            self.anchor = (offset / layout.pitch()) as usize * layout.columns;
        }
        self.offset = offset;
        let (visible, hovered) = output.inner;
        Shown {
            view: View {
                visible,
                hovered,
                columns: layout.columns,
                cell_pixels: layout.cell * ui.ctx().pixels_per_point(),
                order: None,
            },
            open,
            menu,
            copy,
        }
    }

    /// Moves and changes the selection with the keys, unless a control has
    /// them. Returns the file to open, and whether the keys for copying were
    /// pressed.
    fn keys(
        &mut self,
        ui: &egui::Ui,
        layout: Layout,
        selection: &mut Selection,
    ) -> (Option<usize>, bool) {
        if layout.count == 0 || ui.memory(|memory| memory.focused().is_some()) {
            return (None, false);
        }
        let mut open = None;
        let mut copy = false;
        // Words that are selected in a label are copied by egui.
        let words = ui
            .ctx()
            .plugin::<LabelSelectionState>()
            .lock()
            .has_selection();
        let events = ui.input(|input| input.events.clone());
        for event in events {
            if event == egui::Event::Copy {
                copy = !words;
                continue;
            }
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            let command = modifiers.command || modifiers.ctrl;
            let direction = match key {
                Key::ArrowLeft => Direction::Left,
                Key::ArrowRight => Direction::Right,
                Key::ArrowUp => Direction::Up,
                Key::ArrowDown => Direction::Down,
                Key::A if command => {
                    selection.all(layout.count);
                    continue;
                }
                Key::Enter => {
                    open = selection.cursor();
                    continue;
                }
                Key::Escape => {
                    selection.clear();
                    continue;
                }
                _ => continue,
            };
            // With nothing to move from, start at the top of the screen.
            let to = match selection.cursor() {
                Some(from) => step(from, direction, layout.columns, layout.count),
                None => {
                    let row = (self.offset / layout.pitch()).ceil() as usize;
                    (row * layout.columns).min(layout.count - 1)
                }
            };
            if modifiers.shift {
                selection.extend(to, false);
            } else {
                selection.only(to);
            }
            self.reveal = Some(to);
        }
        (open, copy)
    }
}

/// Draws the cells that fall inside `viewport`, and nothing else. Returns the
/// files they show, and the one under the pointer.
fn draw(
    ui: &egui::Ui,
    layout: Layout,
    origin: Pos2,
    viewport: Rect,
    files: &[PathBuf],
    selection: &Selection,
    picture: &impl Fn(usize) -> Picture,
) -> (Range<usize>, Option<usize>) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let font = egui::FontId::proportional(11.0);

    let rows = layout.visible_rows(viewport.min.y, viewport.max.y);
    let visible = (rows.start * layout.columns).min(layout.count)
        ..(rows.end * layout.columns).min(layout.count);
    // All the pictures are painted after all the backgrounds and names. Shapes
    // that use the same texture are drawn together, so this keeps the number
    // of draw calls near the number of pictures.
    let mut pictures = Vec::with_capacity(visible.len());
    // And the marks of the selection go over the pictures.
    let mut marks = Vec::new();
    // Not the pointer resting over the bars around the grid.
    let pointer = ui
        .input(|input| input.pointer.hover_pos())
        .filter(|&at| ui.clip_rect().contains(at))
        // Nor over a window or a list that covers the grid.
        .filter(|&at| {
            let top = ui.ctx().layer_id_at(at);
            top.is_none_or(|layer| layer == ui.layer_id())
        });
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
            let selected = selection.contains(index);
            if selected || selection.cursor() == Some(index) {
                marks.push((rect, selected));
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
    let accent = visuals.selection.stroke.color;
    for (rect, selected) in marks {
        if selected {
            let tint = visuals.selection.bg_fill.gamma_multiply(0.35);
            painter.rect_filled(rect, 4.0, tint);
            let stroke = Stroke::new(3.0, accent);
            painter.rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
        } else {
            // Where the arrow keys are, after it was taken out.
            let stroke = Stroke::new(1.0, accent);
            painter.rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
        }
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
    fn a_cell_is_never_wider_than_the_grid() {
        assert_eq!(Layout::new(10, 80.0, 128.0).cell, 80.0);
        assert_eq!(Layout::new(10, 200.0, 128.0).cell, 128.0);
        // Down to the smallest there is.
        assert_eq!(Layout::new(10, -5.0, 128.0).cell, *CELL_SIZES.start());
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
            grid.show(ui, files, &mut Selection::default(), |_| Picture::Loading);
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

    #[test]
    fn a_point_finds_its_cell() {
        let layout = Layout::new(10, 396.0, 96.0);
        assert_eq!(layout.cell_at(pos2(0.0, 0.0)), Some(0));
        assert_eq!(layout.cell_at(pos2(150.0, 250.0)), Some(9));
        // The gap between cells, past the last column and past the last file.
        assert_eq!(layout.cell_at(pos2(98.0, 10.0)), None);
        assert_eq!(layout.cell_at(pos2(410.0, 10.0)), None);
        assert_eq!(layout.cell_at(pos2(250.0, 250.0)), None);
        assert_eq!(layout.cell_at(pos2(-1.0, 10.0)), None);
    }

    #[test]
    fn scrolls_no_further_than_to_show_a_row() {
        let layout = Layout::new(100, 396.0, 96.0);
        // Row 5 runs from 500 to 596.
        assert_eq!(layout.showing(20, 450.0, 300.0), 450.0);
        assert_eq!(layout.showing(20, 0.0, 300.0), 296.0);
        assert_eq!(layout.showing(20, 900.0, 300.0), 500.0);
        assert_eq!(layout.showing(20, 0.0, 50.0), 500.0);
    }

    /// A window 800 by 600 showing only the grid, driven by events.
    struct Window {
        ctx: egui::Context,
        grid: Grid,
        selection: Selection,
        files: Vec<PathBuf>,
        time: f64,
    }

    impl Window {
        fn new(count: usize) -> Self {
            let mut window = Self {
                ctx: egui::Context::default(),
                grid: Grid::default(),
                selection: Selection::default(),
                files: files(count),
                time: 0.0,
            };
            window.run(Vec::new(), egui::Modifiers::NONE);
            window
        }

        fn run(&mut self, events: Vec<egui::Event>, modifiers: egui::Modifiers) -> Option<usize> {
            // Far enough apart that two clicks are only double when meant.
            self.time += 1.0;
            self.run_at(self.time, events, modifiers)
        }

        fn run_at(
            &mut self,
            time: f64,
            events: Vec<egui::Event>,
            modifiers: egui::Modifiers,
        ) -> Option<usize> {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                time: Some(time),
                events: [vec![egui::Event::ModifiersChanged(modifiers)], events].concat(),
                ..Default::default()
            };
            let mut open = None;
            let mut output = self.ctx.run_ui(input, |ui| {
                let shown = self
                    .grid
                    .show(ui, &self.files, &mut self.selection, |_| Picture::Loading);
                open = shown.open;
            });
            output.textures_delta.clear();
            open
        }

        /// The middle of the cell of a file on the first screen.
        fn middle(&self, index: usize) -> Pos2 {
            let layout = self.grid.layout.unwrap();
            let used = layout.columns as f32 * layout.pitch() - GAP;
            let bar = egui::style::ScrollStyle::solid().allocated_width();
            let margin = ((800.0 - bar - used) / 2.0).floor();
            let column = (index % layout.columns) as f32;
            let row = (index / layout.columns) as f32;
            pos2(
                margin + column * layout.pitch() + layout.cell / 2.0,
                row * layout.pitch() + layout.cell / 2.0,
            )
        }

        fn click(&mut self, index: usize, modifiers: egui::Modifiers) -> Option<usize> {
            let at = self.middle(index);
            self.run(vec![egui::Event::PointerMoved(at)], modifiers);
            self.run(clicks(at), modifiers)
        }

        fn key(&mut self, key: Key, modifiers: egui::Modifiers) -> Option<usize> {
            let event = egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            self.run(vec![event], modifiers)
        }

        fn chosen(&self) -> Vec<usize> {
            (0..self.files.len())
                .filter(|&index| self.selection.contains(index))
                .collect()
        }
    }

    fn clicks(at: Pos2) -> Vec<egui::Event> {
        [true, false]
            .map(|pressed| egui::Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            })
            .into()
    }

    #[test]
    fn the_mouse_selects_and_opens() {
        use egui::Modifiers;
        let mut window = Window::new(100);
        assert_eq!(window.click(2, Modifiers::NONE), None);
        assert_eq!(window.chosen(), [2]);
        window.click(4, Modifiers::COMMAND);
        assert_eq!(window.chosen(), [2, 4]);
        window.click(7, Modifiers::SHIFT);
        assert_eq!(window.chosen(), [4, 5, 6, 7]);

        window.click(1, Modifiers::NONE);
        let at = window.middle(1);
        let time = window.time + 0.1;
        let open = window.run_at(time, clicks(at), Modifiers::NONE);
        assert_eq!(open, Some(1));
    }

    #[test]
    fn the_keys_move_select_and_open() {
        use egui::Modifiers;
        let mut window = Window::new(1_000);
        let columns = window.grid.layout.unwrap().columns;
        window.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(window.chosen(), [0]);
        window.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(window.chosen(), [columns]);
        window.key(Key::ArrowRight, Modifiers::SHIFT);
        assert_eq!(window.chosen(), [columns, columns + 1]);
        assert_eq!(window.key(Key::Enter, Modifiers::NONE), Some(columns + 1));

        window.key(Key::A, Modifiers::COMMAND);
        assert_eq!(window.selection.len(), 1_000);
        window.key(Key::Escape, Modifiers::NONE);
        assert_eq!(window.selection.len(), 0);

        // Moving off the bottom of the screen scrolls after it.
        for _ in 0..10 {
            window.key(Key::ArrowDown, Modifiers::NONE);
        }
        window.run(Vec::new(), Modifiers::NONE);
        let layout = window.grid.layout.unwrap();
        let cursor = window.selection.cursor().unwrap();
        let top = (cursor / layout.columns) as f32 * layout.pitch();
        let (offset, height) = (window.grid.offset, window.grid.view_height);
        assert!(offset <= top && top + layout.cell <= offset + height + 0.5);
        assert!(offset > 0.0);
    }

    #[test]
    fn a_picture_under_a_window_is_not_under_the_pointer() {
        let ctx = egui::Context::default();
        let mut grid = Grid::default();
        let files = files(1_000);
        let hovered = |grid: &mut Grid, covered: bool| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                events: vec![egui::Event::PointerMoved(pos2(400.0, 300.0))],
                ..Default::default()
            };
            let mut hovered = None;
            let mut output = ctx.run_ui(input, |ui| {
                if covered {
                    egui::Modal::new(egui::Id::unique("cover")).show(ui.ctx(), |ui| {
                        ui.allocate_space(vec2(400.0, 300.0));
                    });
                }
                let shown = grid.show(ui, &files, &mut Selection::default(), |_| Picture::Loading);
                hovered = shown.view.hovered;
            });
            output.textures_delta.clear();
            hovered
        };
        hovered(&mut grid, false);
        assert!(hovered(&mut grid, false).is_some());
        for _ in 0..2 {
            hovered(&mut grid, true);
        }
        assert_eq!(hovered(&mut grid, true), None);
    }

    #[test]
    fn coming_back_stays_in_place_or_shows_the_file() {
        let mut window = Window::new(10_000);
        window.grid.drive_to(5_000.0);
        window.run(Vec::new(), egui::Modifiers::NONE);
        let columns = window.grid.layout.unwrap().columns;
        let offset = window.grid.offset;
        assert_eq!(offset, 5_000.0);

        // Something else is shown in the grid's place for a while.
        let mut output = window.ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        window
            .grid
            .restore(Some((offset / 132.0) as usize * columns + columns));
        window.run(Vec::new(), egui::Modifiers::NONE);
        assert_eq!(window.grid.offset, offset);

        window.grid.restore(Some(9_999));
        window.run(Vec::new(), egui::Modifiers::NONE);
        window.run(Vec::new(), egui::Modifiers::NONE);
        let extent = window.grid.extent().unwrap();
        assert_eq!(window.grid.offset, extent.max_offset());
    }
}
