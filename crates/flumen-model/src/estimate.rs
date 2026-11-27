//! How long a task is expected to take.

const MINUTES_PER_HOUR: u32 = 60;
const MS_PER_MINUTE: i64 = 60_000;

/// A length of time above zero, in whole minutes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Estimate(u32);

impl Estimate {
    /// A thousand hours, far past any task.
    pub const MOST_MINUTES: u32 = 60_000;

    pub fn from_minutes(minutes: u32) -> Option<Estimate> {
        (1..=Estimate::MOST_MINUTES)
            .contains(&minutes)
            .then_some(Estimate(minutes))
    }

    /// Reads `30m`, `1h 15m`, or `2h`, in either case and with or without
    /// spaces. Hours come before minutes, and each is given at most once.
    pub fn parse(text: &str) -> Option<Estimate> {
        let text = text.trim().to_ascii_lowercase();
        let (hours, rest) = match text.split_once('h') {
            Some((hours, rest)) => (Some(number(hours)?), rest.trim()),
            None => (None, text.as_str()),
        };
        let minutes = match rest {
            "" => None,
            rest => Some(number(rest.strip_suffix('m')?)?),
        };
        if hours.is_none() && minutes.is_none() {
            return None;
        }
        let total = hours
            .unwrap_or(0)
            .checked_mul(MINUTES_PER_HOUR)?
            .checked_add(minutes.unwrap_or(0))?;
        Estimate::from_minutes(total)
    }

    pub fn minutes(self) -> u32 {
        self.0
    }

    /// The estimate as it is typed, such as `1h 15m`, which `parse` reads.
    pub fn typed(self) -> String {
        hours_and_minutes(self.0)
    }

    /// The time worked beside the estimate, such as "25 of 40 min", or
    /// "1h 5m of 2h" once the estimate reaches an hour.
    pub fn progress(self, worked_ms: i64) -> String {
        let worked = u32::try_from(worked_ms.max(0) / MS_PER_MINUTE).unwrap_or(u32::MAX);
        if self.0 < MINUTES_PER_HOUR {
            format!("{worked} of {} min", self.0)
        } else {
            format!("{} of {}", hours_and_minutes(worked), self.typed())
        }
    }
}

fn hours_and_minutes(total: u32) -> String {
    match (total / MINUTES_PER_HOUR, total % MINUTES_PER_HOUR) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// Digits, with any spaces around them.
fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minutes(text: &str) -> Option<u32> {
        Estimate::parse(text).map(Estimate::minutes)
    }

    #[test]
    fn the_three_typed_shapes_read_as_minutes() {
        assert_eq!(minutes("30m"), Some(30));
        assert_eq!(minutes("1h 15m"), Some(75));
        assert_eq!(minutes("2h"), Some(120));
        assert_eq!(
            minutes("  1H15M "),
            Some(75),
            "case and spaces don't matter"
        );
        assert_eq!(minutes("90m"), Some(90));
        assert_eq!(minutes("1 h 5 m"), Some(65));
    }

    #[test]
    fn bad_input_is_refused() {
        for bad in [
            "",
            " ",
            "h",
            "m",
            "30",
            "1h 15",
            "15m 1h",
            "1h 2h",
            "2m 3m",
            "-5m",
            "+5m",
            "1.5h",
            "0m",
            "0h",
            "0h 0m",
            "soon",
            "1h and 5m",
            "30 min",
            "1001h",
            "99999999999m",
        ] {
            assert_eq!(minutes(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn typed_text_reads_back_as_the_same_estimate() {
        for total in [1, 40, 59, 60, 75, 120, 601, Estimate::MOST_MINUTES] {
            let estimate = Estimate::from_minutes(total).unwrap();
            assert_eq!(Estimate::parse(&estimate.typed()), Some(estimate));
        }
    }

    #[test]
    fn progress_says_the_time_worked_of_the_estimate() {
        let forty = Estimate::from_minutes(40).unwrap();
        assert_eq!(forty.progress(25 * MS_PER_MINUTE), "25 of 40 min");
        assert_eq!(forty.progress(0), "0 of 40 min");
        assert_eq!(forty.progress(59_999), "0 of 40 min", "whole minutes only");
        assert_eq!(forty.progress(50 * MS_PER_MINUTE), "50 of 40 min");
        let two_hours = Estimate::from_minutes(120).unwrap();
        assert_eq!(two_hours.progress(65 * MS_PER_MINUTE), "1h 5m of 2h");
        assert_eq!(two_hours.progress(0), "0m of 2h");
    }
}
