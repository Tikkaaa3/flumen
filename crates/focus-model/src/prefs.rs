use std::ops::RangeInclusive;

use crate::timer::Phase;

/// The timer lengths and the sound and notification switches. A change
/// applies to the next interval, never the running one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Prefs {
    focus_min: u16,
    short_break_min: u16,
    long_break_min: u16,
    long_every: u8,
    countdown_min: u16,
    sound: bool,
    notify: bool,
}

impl Prefs {
    /// Focus, short break, and long break lengths in whole minutes.
    pub const INTERVAL_MINUTES: RangeInclusive<u16> = 1..=180;
    /// A long break comes after this many focus intervals.
    pub const LONG_EVERY: RangeInclusive<u8> = 2..=12;
    pub const COUNTDOWN_MINUTES: RangeInclusive<u16> = 1..=600;

    pub const DEFAULT: Prefs = Prefs {
        focus_min: 25,
        short_break_min: 5,
        long_break_min: 15,
        long_every: 4,
        countdown_min: 10,
        sound: true,
        notify: false,
    };

    /// `None` when a value is outside its range.
    pub fn new(
        focus_min: u16,
        short_break_min: u16,
        long_break_min: u16,
        long_every: u8,
        countdown_min: u16,
        sound: bool,
        notify: bool,
    ) -> Option<Prefs> {
        let minutes = Prefs::INTERVAL_MINUTES;
        let fits = minutes.contains(&focus_min)
            && minutes.contains(&short_break_min)
            && minutes.contains(&long_break_min)
            && Prefs::LONG_EVERY.contains(&long_every)
            && Prefs::COUNTDOWN_MINUTES.contains(&countdown_min);
        fits.then_some(Prefs {
            focus_min,
            short_break_min,
            long_break_min,
            long_every,
            countdown_min,
            sound,
            notify,
        })
    }

    pub fn focus_min(&self) -> u16 {
        self.focus_min
    }

    pub fn short_break_min(&self) -> u16 {
        self.short_break_min
    }

    pub fn long_break_min(&self) -> u16 {
        self.long_break_min
    }

    pub fn long_every(&self) -> u8 {
        self.long_every
    }

    pub fn countdown_min(&self) -> u16 {
        self.countdown_min
    }

    pub fn sound(&self) -> bool {
        self.sound
    }

    pub fn notify(&self) -> bool {
        self.notify
    }

    /// How long a Pomodoro phase runs.
    pub(crate) fn phase_ms(&self, phase: Phase) -> i64 {
        let minutes = match phase {
            Phase::Focus => self.focus_min,
            Phase::ShortBreak => self.short_break_min,
            Phase::LongBreak => self.long_break_min,
        };
        i64::from(minutes) * 60_000
    }

    pub(crate) fn countdown_ms(&self) -> i64 {
        i64::from(self.countdown_min) * 60_000
    }
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_outside_their_ranges_are_refused() {
        assert_eq!(
            Prefs::new(25, 5, 15, 4, 10, true, false),
            Some(Prefs::DEFAULT),
            "the defaults are in range"
        );
        let bad = [
            (0, 5, 15, 4, 10),
            (181, 5, 15, 4, 10),
            (25, 0, 15, 4, 10),
            (25, 5, 181, 4, 10),
            (25, 5, 15, 1, 10),
            (25, 5, 15, 13, 10),
            (25, 5, 15, 4, 0),
            (25, 5, 15, 4, 601),
        ];
        for (focus, short, long, every, countdown) in bad {
            assert_eq!(
                Prefs::new(focus, short, long, every, countdown, true, false),
                None,
                "{focus} {short} {long} {every} {countdown}"
            );
        }
        let edges = Prefs::new(1, 180, 180, 12, 600, false, true).unwrap();
        assert_eq!(
            (
                edges.phase_ms(Phase::Focus),
                edges.phase_ms(Phase::LongBreak),
                edges.countdown_ms()
            ),
            (60_000, 10_800_000, 36_000_000),
            "the ends of each range are allowed"
        );
    }
}
