//! Which files are selected, by their place in the list.

use std::collections::BTreeSet;

#[derive(Debug, Default)]
pub struct Selection {
    chosen: BTreeSet<usize>,
    /// The file the arrow keys move from and Enter opens.
    cursor: Option<usize>,
    /// Goes up whenever which files are selected may have changed.
    revision: u64,
    /// The other end of a Shift selection.
    anchor: Option<usize>,
}

impl Selection {
    pub fn contains(&self, index: usize) -> bool {
        self.chosen.contains(&index)
    }

    pub fn len(&self) -> usize {
        self.chosen.len()
    }

    /// The selected files, in the order of the list.
    pub fn chosen(&self) -> impl Iterator<Item = usize> + '_ {
        self.chosen.iter().copied()
    }

    /// Differs from before if the selection may have changed.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Selects `index` and nothing else.
    pub fn only(&mut self, index: usize) {
        self.revision += 1;
        self.chosen = BTreeSet::from([index]);
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Adds `index`, or takes it out if it is in.
    pub fn toggle(&mut self, index: usize) {
        self.revision += 1;
        if !self.chosen.remove(&index) {
            self.chosen.insert(index);
        }
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Selects from where the selection started to `index`. With `keep`, what
    /// was selected stays.
    pub fn extend(&mut self, index: usize, keep: bool) {
        self.revision += 1;
        let anchor = self.anchor.unwrap_or(index);
        if !keep {
            self.chosen.clear();
        }
        self.chosen.extend(anchor.min(index)..=anchor.max(index));
        self.cursor = Some(index);
        self.anchor = Some(anchor);
    }

    /// Selects the first `count` files.
    pub fn all(&mut self, count: usize) {
        self.revision += 1;
        self.chosen = (0..count).collect();
    }

    /// The list of files changed. `moved` says where each is now, if it is
    /// still in it.
    pub fn remap(&mut self, moved: impl Fn(usize) -> Option<usize>) {
        self.revision += 1;
        self.chosen = self
            .chosen
            .iter()
            .filter_map(|&index| moved(index))
            .collect();
        self.cursor = self.cursor.and_then(&moved);
        self.anchor = self.anchor.and_then(&moved);
    }

    pub fn clear(&mut self) {
        self.revision += 1;
        self.chosen.clear();
        self.anchor = self.cursor;
    }
}

/// An arrow key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Where an arrow key takes the cursor from `from`, in a grid of `columns`
/// holding `count` files. `count` is not 0.
pub fn step(from: usize, direction: Direction, columns: usize, count: usize) -> usize {
    let last = count - 1;
    match direction {
        Direction::Left => from.saturating_sub(1),
        Direction::Right => (from + 1).min(last),
        Direction::Up => from.checked_sub(columns).unwrap_or(from),
        // From the row above a short last row, down goes to the last file.
        Direction::Down if from / columns < last / columns => (from + columns).min(last),
        Direction::Down => from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(selection: &Selection) -> Vec<usize> {
        selection.chosen().collect()
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let mut selection = Selection::default();
        selection.only(3);
        selection.toggle(7);
        selection.toggle(9);
        selection.toggle(7);
        assert_eq!(chosen(&selection), [3, 9]);

        // From the last file clicked without Shift, which was 7.
        selection.extend(5, false);
        assert_eq!(chosen(&selection), [5, 6, 7]);
        selection.extend(8, false);
        assert_eq!(chosen(&selection), [7, 8]);
        assert_eq!(selection.cursor(), Some(8));

        selection.toggle(1);
        selection.extend(2, true);
        assert_eq!(chosen(&selection), [1, 2, 7, 8]);
    }

    #[test]
    fn extending_with_nothing_selected_selects_one() {
        let mut selection = Selection::default();
        selection.extend(4, false);
        assert_eq!(chosen(&selection), [4]);
    }

    #[test]
    fn the_selection_follows_its_files_when_the_list_changes() {
        let mut selection = Selection::default();
        selection.only(1);
        selection.toggle(2);
        selection.toggle(4);
        // File 2 is gone, and two new ones come first.
        selection.remap(|index| (index != 2).then_some(index + 2));
        assert_eq!(chosen(&selection), [3, 6]);
        assert_eq!(selection.cursor(), Some(6));
    }

    #[test]
    fn selecting_all_and_clearing_keep_the_cursor() {
        let mut selection = Selection::default();
        selection.only(2);
        selection.all(5);
        assert_eq!((selection.len(), selection.cursor()), (5, Some(2)));
        selection.clear();
        assert_eq!((selection.len(), selection.cursor()), (0, Some(2)));
    }

    #[test]
    fn arrows_stop_at_the_edges() {
        use Direction::{Down, Left, Right, Up};
        // Ten files in rows of four: 0-3, 4-7, 8-9.
        let go = |from, direction| step(from, direction, 4, 10);
        assert_eq!((go(0, Left), go(0, Up), go(2, Up)), (0, 0, 2));
        assert_eq!((go(3, Right), go(9, Right)), (4, 9));
        assert_eq!((go(5, Up), go(1, Down)), (1, 5));
        assert_eq!((go(5, Down), go(7, Down), go(8, Down)), (9, 9, 8));
    }
}
