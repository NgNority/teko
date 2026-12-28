//! The pictures that wait, in the order to take them.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::library::{PictureId, Waiting};

#[derive(Default)]
pub struct Queue {
    /// Those the user asked for first. Ones that have left stay until they
    /// reach the front.
    order: VecDeque<PictureId>,
    /// Those in `order` that still wait, and whether the user asked for them.
    waiting: HashMap<PictureId, bool>,
    /// The pictures on screen, whether they wait or not.
    screen: Vec<PictureId>,
    /// Those whose files could not be opened: not tried again until something
    /// changes.
    later: HashSet<PictureId>,
    /// Those the user chose since tagging was last paused, which a pause does
    /// not hold.
    chosen: HashSet<PictureId>,
}

impl Queue {
    /// Takes what the library says waits, in its order.
    pub fn fill(&mut self, waiting: Vec<Waiting>) {
        let waiting = waiting
            .into_iter()
            .filter(|each| !self.later.contains(&each.picture));
        self.order.clear();
        self.waiting.clear();
        for each in waiting {
            self.order.push_back(each.picture);
            self.waiting.insert(each.picture, each.asked);
        }
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.waiting.clear();
    }

    pub fn on_screen(&mut self, pictures: Vec<PictureId>) {
        self.screen = pictures;
    }

    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn contains(&self, picture: PictureId) -> bool {
        self.waiting.contains_key(&picture)
    }

    /// The next to tag, other than `not`: one the user asked for, else one on
    /// screen, else the first there is.
    pub fn next(&mut self, not: Option<PictureId>) -> Option<PictureId> {
        while let Some(first) = self.order.front()
            && !self.waiting.contains_key(first)
        {
            self.order.pop_front();
        }
        let waits = |picture: &PictureId| Some(*picture) != not && self.contains(*picture);
        let asked = self
            .order
            .iter()
            .take_while(|picture| self.waiting.get(picture) != Some(&false))
            .find(|picture| waits(picture));
        asked
            .or_else(|| self.screen.iter().find(|picture| waits(picture)))
            .or_else(|| self.order.iter().find(|picture| waits(picture)))
            .copied()
    }

    /// The user chose these during a pause.
    pub fn choose(&mut self, pictures: &[PictureId]) {
        self.chosen.extend(pictures);
    }

    /// A pause holds everything, also what was chosen before it.
    pub fn hold_chosen(&mut self) {
        self.chosen.clear();
    }

    /// The next of those chosen during a pause, other than `not`.
    pub fn next_chosen(&self, not: Option<PictureId>) -> Option<PictureId> {
        self.order
            .iter()
            .find(|&&picture| {
                Some(picture) != not && self.contains(picture) && self.is_chosen(picture)
            })
            .copied()
    }

    /// How many of those chosen during a pause wait.
    pub fn chosen(&self) -> usize {
        let waits = self
            .chosen
            .iter()
            .filter(|&&picture| self.contains(picture));
        waits.count()
    }

    pub fn is_chosen(&self, picture: PictureId) -> bool {
        self.chosen.contains(&picture)
    }

    pub fn done(&mut self, picture: PictureId) {
        self.waiting.remove(&picture);
        self.chosen.remove(&picture);
    }

    /// Its file cannot be opened now.
    pub fn not_now(&mut self, picture: PictureId) {
        self.done(picture);
        self.later.insert(picture);
    }

    /// Forgets which files could not be opened.
    pub fn try_again(&mut self) {
        self.later.clear();
    }

    /// Moves a picture to the back, also one the user asked for or on screen.
    pub fn put_back(&mut self, picture: PictureId) {
        if let Some(asked) = self.waiting.get_mut(&picture) {
            *asked = false;
            self.order.retain(|&other| other != picture);
            self.order.push_back(picture);
            self.screen.retain(|&other| other != picture);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids<const N: usize>(numbers: [i64; N]) -> [PictureId; N] {
        numbers.map(PictureId)
    }

    fn filled(asked: &[i64], rest: &[i64]) -> Queue {
        let waiting = |numbers: &[i64], asked| {
            numbers
                .iter()
                .map(move |&number| Waiting {
                    picture: PictureId(number),
                    asked,
                })
                .collect::<Vec<_>>()
        };
        let mut queue = Queue::default();
        queue.fill([waiting(asked, true), waiting(rest, false)].concat());
        queue
    }

    /// Takes them all.
    fn order(queue: &mut Queue) -> Vec<i64> {
        std::iter::from_fn(|| {
            let next = queue.next(None)?;
            queue.done(next);
            Some(next.0)
        })
        .collect()
    }

    #[test]
    fn asked_for_first_then_on_screen_then_the_rest() {
        let mut queue = filled(&[7, 9], &[1, 2, 3, 4, 5]);
        queue.on_screen(ids([4, 8, 2]).to_vec());
        assert_eq!(order(&mut queue), [7, 9, 4, 2, 1, 3, 5]);
    }

    #[test]
    fn those_chosen_during_a_pause_are_told_apart() {
        let mut queue = filled(&[5], &[1, 2]);
        let [one, two, five, six] = ids([1, 2, 5, 6]);
        // Asked for before the pause, so not chosen during it.
        assert_eq!((queue.chosen(), queue.next_chosen(None)), (0, None));
        queue.choose(&[two, one, six]);
        assert_eq!(queue.chosen(), 2, "the last does not wait");
        assert!(queue.is_chosen(one) && !queue.is_chosen(five));
        assert_eq!(queue.next_chosen(Some(one)), Some(two));
        queue.done(one);
        queue.hold_chosen();
        assert_eq!((queue.chosen(), queue.next_chosen(None)), (0, None));
    }

    #[test]
    fn the_one_being_read_is_passed_over() {
        let mut queue = filled(&[], &[1, 2]);
        let [one, two] = ids([1, 2]);
        assert_eq!(queue.next(Some(one)), Some(two));
        queue.done(two);
        assert_eq!(queue.next(Some(one)), None);
        assert_eq!(queue.next(None), Some(one));
    }

    #[test]
    fn one_put_back_waits_for_the_others() {
        let mut queue = filled(&[1], &[2, 3]);
        queue.on_screen(ids([2]).to_vec());
        queue.put_back(PictureId(1));
        queue.put_back(PictureId(2));
        assert_eq!(order(&mut queue), [3, 1, 2]);
    }

    #[test]
    fn one_that_cannot_be_opened_stays_out_until_something_changes() {
        let mut queue = filled(&[], &[1, 2]);
        queue.not_now(PictureId(1));
        assert_eq!(queue.len(), 1);
        let again = |queue: &mut Queue| {
            let waiting = ids([1, 2]).map(|picture| Waiting {
                picture,
                asked: false,
            });
            queue.fill(waiting.to_vec());
            queue.len()
        };
        assert_eq!(again(&mut queue), 1);
        queue.try_again();
        assert_eq!(again(&mut queue), 2);
    }
}
