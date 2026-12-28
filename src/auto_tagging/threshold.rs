//! The "Tag threshold" slider: how a tagger's own thresholds move with it.

use crate::settings::NORMAL;

/// What the ends of the slider add to or take from the logarithm of the odds
/// that a score stands for. It moves a threshold of 0.6 to 0.17 or 0.92, and
/// one of 0.17 to 0.03 or 0.6, so that every tagger has room both ways.
const REACH: f32 = 2.0;

/// What a score must reach, where the tagger itself asks `needed` and the
/// slider is at `threshold`.
pub fn adjusted(needed: f32, threshold: u8) -> f32 {
    if threshold == NORMAL || needed <= 0.0 || needed >= 1.0 {
        return needed;
    }
    let shift = REACH * (f32::from(threshold) - f32::from(NORMAL)) / f32::from(NORMAL);
    let odds = needed / (1.0 - needed) * shift.exp();
    odds / (1.0 + odds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_is_the_taggers_own_and_each_side_moves_away_from_it() {
        for needed in [0.17, 0.4, 0.6094, 0.9] {
            assert_eq!(adjusted(needed, NORMAL), needed);
            let mut last = 0.0;
            for threshold in 0..=100 {
                let now = adjusted(needed, threshold);
                assert!(now > last && now < 1.0, "{needed} at {threshold}: {now}");
                last = now;
            }
        }
        assert!((adjusted(0.6, 0) - 0.169).abs() < 0.001);
        assert!((adjusted(0.6, 100) - 0.917).abs() < 0.001);
        // Nothing to move.
        assert_eq!(adjusted(0.0, 100), 0.0);
        assert_eq!(adjusted(1.0, 0), 1.0);
    }
}
