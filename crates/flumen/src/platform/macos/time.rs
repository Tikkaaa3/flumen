//! The wall clock, by the time zone the Mac is set to.

use flumen_model::{Day, Timestamp};

use crate::platform::LocalTime;

/// The local calendar date at `at`, with the daylight saving rules of that
/// date. A time the system can't convert falls back to the UTC date.
pub fn local_day(at: Timestamp) -> Day {
    local_time(at).day
}

/// The local date and time of day at `at`, as `local_day` reads it. A time
/// the system can't convert falls back to UTC.
pub fn local_time(at: Timestamp) -> LocalTime {
    let ms = at.as_millis();
    let seconds: libc::time_t = ms.div_euclid(1000);
    // SAFETY: `tm` is a plain C struct for which all zeroes is a valid value.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are to live values of the types the call takes.
    let converted = !unsafe { libc::localtime_r(&seconds, &mut local) }.is_null();
    let day = Day::from_civil(
        local.tm_year + 1900,
        local.tm_mon as u32 + 1,
        local.tm_mday as u32,
    );
    match day {
        Some(day) if converted => LocalTime {
            day,
            hour: local.tm_hour as u16,
            minute: local.tm_min as u16,
        },
        _ => LocalTime {
            day: Day::from_days(ms.div_euclid(86_400_000) as i32),
            hour: (ms.rem_euclid(86_400_000) / 3_600_000) as u16,
            minute: (ms.rem_euclid(3_600_000) / 60_000) as u16,
        },
    }
}

/// Converts a local calendar date and 24-hour wall-clock time to a UTC
/// `Timestamp`, with the daylight saving rules of that date. Falls back to
/// UTC if the system can't convert the date.
pub fn local_to_timestamp(day: Day, hour: u16, minute: u16) -> Timestamp {
    let (hour, minute) = (hour.min(23), minute.min(59));
    let (year, month, date) = day.civil();
    // SAFETY: as in `local_time`.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    local.tm_year = year - 1900;
    local.tm_mon = month as i32 - 1;
    local.tm_mday = date as i32;
    local.tm_hour = i32::from(hour);
    local.tm_min = i32::from(minute);
    // The system finds out whether daylight saving is on then.
    local.tm_isdst = -1;
    // SAFETY: the pointer is to a live `tm`, which the call may normalize.
    let seconds = unsafe { libc::mktime(&mut local) };
    // -1 is the call's failure. As a time it is one second before 1970, which
    // no whole minute is.
    if seconds == -1 {
        return Timestamp::from_millis(
            i64::from(day.days()) * 86_400_000
                + i64::from(hour) * 3_600_000
                + i64::from(minute) * 60_000,
        );
    }
    Timestamp::from_millis(seconds * 1000)
}
