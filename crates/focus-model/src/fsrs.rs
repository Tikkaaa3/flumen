//! Lightweight, zero-config spaced repetition using FSRS-4.5 default weights
//! and a calm 90% target retention.

use crate::day::Day;
use crate::id::{BlockId, SpaceId};
use crate::review::Grade;

/// Standard FSRS-4.5 default parameters.
const W: [f64; 17] = [
    0.4072, 1.1829, 3.1262, 15.4722, 7.2102, 0.5316, 1.0651, 0.0234, 1.616, 0.1544, 1.0824,
    1.9813, 0.0953, 0.2975, 2.2042, 0.2407, 2.9466,
];

const FACTOR: f64 = 19.0 / 81.0;
const DECAY: f64 = -0.5;
const MIN_STABILITY: f64 = 0.1;
const MIN_DIFFICULTY: f64 = 1.0;
const MAX_DIFFICULTY: f64 = 10.0;
const MAX_INTERVAL_DAYS: i32 = 36_500;

/// Stored FSRS scheduling state for a single flashcard block.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CardSchedule {
    pub block: BlockId,
    pub space: SpaceId,
    pub due_day: Day,
    pub last_day: Option<Day>,
    pub stability: f32,
    pub difficulty: f32,
    pub reps: u32,
    pub lapses: u32,
}

impl CardSchedule {
    /// Rebuilds a schedule from stored SQLite columns, rejecting non-finite or
    /// out-of-range parameters.
    #[expect(clippy::too_many_arguments, reason = "one argument per stored column")]
    pub fn from_stored(
        block: BlockId,
        space: SpaceId,
        due_day: Day,
        last_day: Option<Day>,
        stability: f32,
        difficulty: f32,
        reps: u32,
        lapses: u32,
    ) -> Option<CardSchedule> {
        if !stability.is_finite()
            || stability <= 0.0
            || !difficulty.is_finite()
            || !(MIN_DIFFICULTY as f32..=MAX_DIFFICULTY as f32).contains(&difficulty)
        {
            return None;
        }
        Some(CardSchedule {
            block,
            space,
            due_day,
            last_day,
            stability,
            difficulty,
            reps,
            lapses,
        })
    }

    /// True when the card is scheduled for `today` or earlier.
    pub fn is_due(&self, today: Day) -> bool {
        self.due_day <= today
    }

    /// Computes the next FSRS schedule after grading a card on `today`.
    /// Passing `current = None` treats the card as new (first review).
    pub fn review(
        current: Option<&CardSchedule>,
        block: BlockId,
        space: SpaceId,
        grade: Grade,
        today: Day,
    ) -> CardSchedule {
        let intervals = Self::preview_intervals(current, today);
        let (stability, difficulty, reps, lapses, interval) = match current.filter(|s| s.reps > 0) {
            None => {
                let (s, d) = initial_state(grade);
                let interval = intervals[grade.index()];
                (s, d, 1, 0, interval)
            }
            Some(prev) => {
                let elapsed = prev
                    .last_day
                    .map_or(0, |last| today.days().saturating_sub(last.days()).max(0))
                    as f64;
                let s = f64::from(prev.stability).clamp(MIN_STABILITY, MAX_INTERVAL_DAYS as f64);
                let d = f64::from(prev.difficulty).clamp(MIN_DIFFICULTY, MAX_DIFFICULTY);
                let (next_s, next_d) = next_state(s, d, elapsed, grade);
                let interval = intervals[grade.index()];
                let lapses = prev.lapses.saturating_add(u32::from(grade == Grade::Again));
                (next_s, next_d, prev.reps.saturating_add(1), lapses, interval)
            }
        };
        CardSchedule {
            block,
            space,
            due_day: today.plus(interval),
            last_day: Some(today),
            stability: stability as f32,
            difficulty: difficulty as f32,
            reps,
            lapses,
        }
    }

    /// Next interval in days for `[Again, Hard, Good, Easy]` if reviewed on
    /// `today`. `0` means due immediately / re-queued in the current session.
    pub fn preview_intervals(current: Option<&CardSchedule>, today: Day) -> [i32; 4] {
        let (raw_hard, raw_good, raw_easy, same_day) = match current.filter(|s| s.reps > 0) {
            None => (
                days_from_stability(initial_state(Grade::Hard).0),
                days_from_stability(initial_state(Grade::Good).0),
                days_from_stability(initial_state(Grade::Easy).0),
                false,
            ),
            Some(prev) => {
                let elapsed = prev
                    .last_day
                    .map_or(0, |last| today.days().saturating_sub(last.days()).max(0))
                    as f64;
                let s = f64::from(prev.stability).clamp(MIN_STABILITY, MAX_INTERVAL_DAYS as f64);
                let d = f64::from(prev.difficulty).clamp(MIN_DIFFICULTY, MAX_DIFFICULTY);
                (
                    days_from_stability(next_state(s, d, elapsed, Grade::Hard).0),
                    days_from_stability(next_state(s, d, elapsed, Grade::Good).0),
                    days_from_stability(next_state(s, d, elapsed, Grade::Easy).0),
                    elapsed == 0.0,
                )
            }
        };
        let hard = raw_hard.clamp(1, MAX_INTERVAL_DAYS);
        let good = if !same_day && raw_good <= hard {
            (hard + 1).min(MAX_INTERVAL_DAYS)
        } else {
            raw_good.max(hard).clamp(1, MAX_INTERVAL_DAYS)
        };
        let easy = raw_easy.max((good + 1).min(MAX_INTERVAL_DAYS));
        [0, hard, good, easy]
    }
}

/// Calm, compact interval text for a grading button hint (`now`, `1d`, `3d`,
/// `2w`, `2mo`, `1.5y`).
pub fn format_interval(days: i32) -> String {
    if days <= 0 {
        return "now".to_owned();
    }
    if days < 14 {
        return format!("{days}d");
    }
    if days < 30 {
        let weeks = (days + 3) / 7;
        return format!("{weeks}w");
    }
    if days < 365 {
        let months = ((days as f64 / 30.0) * 10.0).round() / 10.0;
        if (months - months.round()).abs() < 0.05 {
            return format!("{}mo", months.round() as i32);
        }
        return format!("{months:.1}mo");
    }
    let years = ((days as f64 / 365.0) * 10.0).round() / 10.0;
    if (years - years.round()).abs() < 0.05 {
        format!("{}y", years.round() as i32)
    } else {
        format!("{years:.1}y")
    }
}

fn rating(grade: Grade) -> f64 {
    match grade {
        Grade::Again => 1.0,
        Grade::Hard => 2.0,
        Grade::Good => 3.0,
        Grade::Easy => 4.0,
    }
}

fn retrievability(elapsed_days: f64, stability: f64) -> f64 {
    let t = elapsed_days.max(0.0);
    let s = stability.max(MIN_STABILITY);
    (1.0 + FACTOR * t / s).powf(DECAY)
}

fn initial_state(grade: Grade) -> (f64, f64) {
    let g = rating(grade);
    let s = W[grade.index()].max(MIN_STABILITY);
    let d = (W[4] - (g - 3.0) * W[5]).clamp(MIN_DIFFICULTY, MAX_DIFFICULTY);
    (s, d)
}

fn next_state(s: f64, d: f64, elapsed_days: f64, grade: Grade) -> (f64, f64) {
    let g = rating(grade);
    let r = retrievability(elapsed_days, s);
    let next_d =
        (W[7] * W[4] + (1.0 - W[7]) * (d - W[6] * (g - 3.0))).clamp(MIN_DIFFICULTY, MAX_DIFFICULTY);
    let next_s = match grade {
        Grade::Again => {
            let s_f = W[11]
                * d.powf(-W[12])
                * ((s + 1.0).powf(W[13]) - 1.0)
                * (W[14] * (1.0 - r)).exp();
            s_f.clamp(MIN_STABILITY, s.min(MAX_INTERVAL_DAYS as f64))
        }
        Grade::Hard | Grade::Good | Grade::Easy => {
            if elapsed_days <= 0.0 {
                // Same-day review (after a lapse or during Study all): keep
                // stability calm and bounded so repeated same-day reviews never
                // inflate intervals exponentially.
                match grade {
                    Grade::Hard => (s * 0.95).clamp(0.5, s.max(0.5)),
                    Grade::Good => s.clamp(1.0, MAX_INTERVAL_DAYS as f64),
                    Grade::Easy => s.clamp(2.0, MAX_INTERVAL_DAYS as f64),
                    Grade::Again => unreachable!(),
                }
            } else {
                let hard_penalty = if grade == Grade::Hard { W[15] } else { 1.0 };
                let easy_bonus = if grade == Grade::Easy { W[16] } else { 1.0 };
                let gain = W[8].exp()
                    * (11.0 - d)
                    * s.powf(-W[9])
                    * ((W[10] * (1.0 - r)).exp() - 1.0)
                    * hard_penalty
                    * easy_bonus;
                (s * (gain + 1.0)).clamp(MIN_STABILITY, MAX_INTERVAL_DAYS as f64)
            }
        }
    };
    (next_s, next_d)
}

fn days_from_stability(stability: f64) -> i32 {
    // At target retention R = 0.90, I(S) = S * (0.9^(-2) - 1) / (19/81) = S.
    stability.round().clamp(1.0, MAX_INTERVAL_DAYS as f64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bid(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn sid(n: u8) -> SpaceId {
        SpaceId::from_bytes(&[n; 16]).unwrap()
    }

    #[test]
    fn retrievability_is_ninety_percent_at_stability_days() {
        let r = retrievability(10.0, 10.0);
        assert!((r - 0.9).abs() < 1e-6, "got {r}");
        assert!((retrievability(0.0, 10.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn new_card_intervals_are_ordered_and_calm() {
        let today = Day::from_days(20_000);
        let [again, hard, good, easy] = CardSchedule::preview_intervals(None, today);
        assert_eq!(again, 0);
        assert!(hard >= 1);
        assert!(good > hard);
        assert!(easy > good);
        assert_eq!([again, hard, good, easy], [0, 1, 3, 15]);
    }

    #[test]
    fn repeated_good_reviews_grow_intervals_smoothly() {
        let mut day = Day::from_days(20_000);
        let mut sched = CardSchedule::review(None, bid(1), sid(1), Grade::Good, day);
        let mut prev_interval = sched.due_day.days() - day.days();
        assert_eq!(sched.reps, 1);
        assert_eq!(sched.lapses, 0);
        for _ in 0..4 {
            day = sched.due_day;
            sched = CardSchedule::review(Some(&sched), bid(1), sid(1), Grade::Good, day);
            let ivl = sched.due_day.days() - day.days();
            assert!(
                ivl > prev_interval,
                "interval should grow: {prev_interval} -> {ivl}"
            );
            prev_interval = ivl;
        }
        assert_eq!(sched.reps, 5);
        assert_eq!(sched.lapses, 0);
    }

    #[test]
    fn lapse_reduces_stability_and_schedules_due_today() {
        let day0 = Day::from_days(20_000);
        let s1 = CardSchedule::review(None, bid(1), sid(1), Grade::Easy, day0);
        let day1 = s1.due_day;
        let s2 = CardSchedule::review(Some(&s1), bid(1), sid(1), Grade::Good, day1);
        let day2 = s2.due_day;
        let lapsed = CardSchedule::review(Some(&s2), bid(1), sid(1), Grade::Again, day2);
        assert_eq!(lapsed.due_day, day2);
        assert_eq!(lapsed.lapses, 1);
        assert!(lapsed.stability <= s2.stability);
        assert!(lapsed.is_due(day2));

        // Passing it later the same session graduates it to at least tomorrow.
        let recovered = CardSchedule::review(Some(&lapsed), bid(1), sid(1), Grade::Good, day2);
        assert!(recovered.due_day > day2);
        assert!(!recovered.is_due(day2));
    }

    #[test]
    fn from_stored_rejects_invalid_values() {
        let day = Day::from_days(20_000);
        assert!(CardSchedule::from_stored(bid(1), sid(1), day, None, 0.0, 5.0, 1, 0).is_none());
        assert!(CardSchedule::from_stored(bid(1), sid(1), day, None, f32::NAN, 5.0, 1, 0).is_none());
        assert!(CardSchedule::from_stored(bid(1), sid(1), day, None, 3.0, 0.5, 1, 0).is_none());
        assert!(CardSchedule::from_stored(bid(1), sid(1), day, None, 3.0, 10.5, 1, 0).is_none());
        assert!(CardSchedule::from_stored(bid(1), sid(1), day, Some(day), 3.0, 5.0, 1, 0).is_some());
    }

    #[test]
    fn format_interval_is_concise() {
        assert_eq!(format_interval(0), "now");
        assert_eq!(format_interval(1), "1d");
        assert_eq!(format_interval(13), "13d");
        assert_eq!(format_interval(14), "2w");
        assert_eq!(format_interval(30), "1mo");
        assert_eq!(format_interval(45), "1.5mo");
        assert_eq!(format_interval(365), "1y");
        assert_eq!(format_interval(548), "1.5y");
    }
}
