//! The app's one reading of the time: the system clock plus an offset.
//! `--clock-offset <ms>` sets the offset at launch and a replay's `advance`
//! step adds to it, so a check can move the time without waiting for it.

use flumen_model::{Day, Timestamp};
use gpui::{App, Global};

use crate::platform;

pub struct Clock {
    offset_ms: i64,
}

impl Global for Clock {}

impl Clock {
    pub fn init(offset_ms: i64, cx: &mut App) {
        cx.set_global(Clock { offset_ms });
    }

    pub fn now(cx: &App) -> Timestamp {
        let offset = cx.global::<Clock>().offset_ms;
        Timestamp::from_millis(Timestamp::now().as_millis().saturating_add(offset))
    }

    /// Today's local date at the clock's time.
    pub fn today(cx: &App) -> Day {
        platform::local_day(Clock::now(cx))
    }

    pub fn offset_ms(cx: &App) -> i64 {
        cx.global::<Clock>().offset_ms
    }

    pub fn advance(by_ms: i64, cx: &mut App) {
        let clock = cx.global_mut::<Clock>();
        clock.offset_ms = clock.offset_ms.saturating_add(by_ms);
    }
}

/// A length such as `25m`, `90s`, `1500ms`, `2h`, or `3d`, in milliseconds.
pub fn parse_duration(text: &str) -> Result<i64, String> {
    let bad = || format!("{text:?} is not a length such as 25m, 90s, 1500ms, 2h, or 3d");
    let split = text.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (number, unit) = text.split_at(split);
    let number: i64 = number.parse().map_err(|_| bad())?;
    let unit_ms = match unit {
        "ms" => 1,
        "s" => 1000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return Err(bad()),
    };
    number.checked_mul(unit_ms).ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_in_each_unit() {
        let read: Vec<Result<i64, String>> = ["25m", "90s", "1500ms", "2h", "3d", "0s"]
            .into_iter()
            .map(parse_duration)
            .collect();
        assert_eq!(
            read,
            vec![
                Ok(1_500_000),
                Ok(90_000),
                Ok(1500),
                Ok(7_200_000),
                Ok(259_200_000),
                Ok(0)
            ]
        );
        assert_eq!(
            parse_duration("25"),
            Err("\"25\" is not a length such as 25m, 90s, 1500ms, 2h, or 3d".into())
        );
        assert!(parse_duration("m").is_err());
        assert!(parse_duration("5w").is_err());
        assert!(parse_duration("-5m").is_err());
    }
}
