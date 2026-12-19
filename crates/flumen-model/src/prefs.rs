use std::ops::RangeInclusive;

use crate::timer::Phase;

/// How a due task reminder notifies you. Calm by default: text toast only.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReminderMode {
    #[default]
    ToastOnly,
    Chime,
    Voice,
}

impl ReminderMode {
    pub const ALL: [ReminderMode; 3] = [
        ReminderMode::ToastOnly,
        ReminderMode::Chime,
        ReminderMode::Voice,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ReminderMode::ToastOnly => "toast",
            ReminderMode::Chime => "chime",
            ReminderMode::Voice => "voice",
        }
    }

    pub fn from_key(key: &str) -> Option<ReminderMode> {
        match key {
            "toast" => Some(ReminderMode::ToastOnly),
            "chime" => Some(ReminderMode::Chime),
            "voice" => Some(ReminderMode::Voice),
            _ => None,
        }
    }
}

/// The timer lengths, sound and notification switches, task reminder
/// preferences, and how often to remind you to get up. A timer length change applies to the next interval, never
/// the running one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Prefs {
    focus_min: u16,
    short_break_min: u16,
    long_break_min: u16,
    long_every: u8,
    countdown_min: u16,
    sound: bool,
    notify: bool,
    reminder_mode: ReminderMode,
    hold_reminders_in_focus: bool,
    /// Minutes at the desk before a reminder to move; 0 is off.
    move_every_min: u16,
    /// Whether the reminder to move chimes as well as showing its toast.
    move_sound: bool,
}

impl Prefs {
    /// Focus, short break, and long break lengths in whole minutes.
    pub const INTERVAL_MINUTES: RangeInclusive<u16> = 1..=180;
    /// A long break comes after this many focus intervals.
    pub const LONG_EVERY: RangeInclusive<u8> = 2..=12;
    pub const COUNTDOWN_MINUTES: RangeInclusive<u16> = 1..=600;
    /// The movement reminder's choices: off, then every 30, 45, or 60
    /// minutes at the desk.
    pub const MOVE_EVERY: [u16; 4] = [0, 30, 45, 60];
    /// The most minutes a stored movement reminder may hold.
    pub const MOVE_EVERY_MAX: u16 = 240;

    pub const DEFAULT: Prefs = Prefs {
        focus_min: 25,
        short_break_min: 5,
        long_break_min: 15,
        long_every: 4,
        countdown_min: 10,
        sound: true,
        notify: false,
        reminder_mode: ReminderMode::ToastOnly,
        hold_reminders_in_focus: true,
        move_every_min: 0,
        move_sound: false,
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
            reminder_mode: ReminderMode::ToastOnly,
            hold_reminders_in_focus: true,
            move_every_min: 0,
            move_sound: false,
        })
    }

    /// These prefs with other lengths, and every switch kept. `None` when
    /// a length is outside its range.
    pub fn with_lengths(
        self,
        focus_min: u16,
        short_break_min: u16,
        long_break_min: u16,
        long_every: u8,
        countdown_min: u16,
    ) -> Option<Prefs> {
        Prefs::new(
            focus_min,
            short_break_min,
            long_break_min,
            long_every,
            countdown_min,
            self.sound,
            self.notify,
        )
        .map(|next| Prefs {
            reminder_mode: self.reminder_mode,
            hold_reminders_in_focus: self.hold_reminders_in_focus,
            move_every_min: self.move_every_min,
            move_sound: self.move_sound,
            ..next
        })
    }

    pub fn with_reminder_mode(mut self, mode: ReminderMode) -> Prefs {
        self.reminder_mode = mode;
        self
    }

    pub fn with_hold_reminders_in_focus(mut self, hold: bool) -> Prefs {
        self.hold_reminders_in_focus = hold;
        self
    }

    /// Minutes at the desk before a reminder to move, 0 for off; more
    /// than `MOVE_EVERY_MAX` is taken as that.
    pub fn with_move_every_min(mut self, minutes: u16) -> Prefs {
        self.move_every_min = minutes.min(Prefs::MOVE_EVERY_MAX);
        self
    }

    pub fn with_move_sound(mut self, sound: bool) -> Prefs {
        self.move_sound = sound;
        self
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

    pub fn reminder_mode(&self) -> ReminderMode {
        self.reminder_mode
    }

    pub fn hold_reminders_in_focus(&self) -> bool {
        self.hold_reminders_in_focus
    }

    /// Minutes at the desk before a reminder to move; 0 is off.
    pub fn move_every_min(&self) -> u16 {
        self.move_every_min
    }

    /// Whether the reminder to move chimes; off until someone turns it on.
    pub fn move_sound(&self) -> bool {
        self.move_sound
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

    #[test]
    fn reminder_prefs_default_calm_and_round_trip_keys() {
        assert_eq!(Prefs::DEFAULT.reminder_mode(), ReminderMode::ToastOnly);
        assert!(Prefs::DEFAULT.hold_reminders_in_focus());
        for mode in ReminderMode::ALL {
            assert_eq!(ReminderMode::from_key(mode.key()), Some(mode));
        }
        assert_eq!(ReminderMode::from_key("loud"), None);
        let custom = Prefs::DEFAULT
            .with_reminder_mode(ReminderMode::Voice)
            .with_hold_reminders_in_focus(false);
        assert_eq!(custom.reminder_mode(), ReminderMode::Voice);
        assert!(!custom.hold_reminders_in_focus());
    }

    #[test]
    fn the_movement_reminder_is_off_by_default_and_capped() {
        assert_eq!(Prefs::DEFAULT.move_every_min(), 0);
        assert_eq!(
            Prefs::new(25, 5, 15, 4, 10, true, false)
                .unwrap()
                .move_every_min(),
            0
        );
        assert_eq!(Prefs::DEFAULT.with_move_every_min(30).move_every_min(), 30);
        assert_eq!(
            Prefs::DEFAULT.with_move_every_min(999).move_every_min(),
            240
        );
        assert!(!Prefs::DEFAULT.move_sound());
        assert!(Prefs::DEFAULT.with_move_sound(true).move_sound());
    }
}
