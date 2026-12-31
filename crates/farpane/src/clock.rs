//! The date and the time, as the system tells them.

use std::fmt;

#[cfg(windows)]
use windows::Win32::Foundation::SYSTEMTIME;
#[cfg(windows)]
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

/// A moment, in the parts of a calendar and a clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

#[cfg(windows)]
impl From<SYSTEMTIME> for Time {
    fn from(time: SYSTEMTIME) -> Self {
        Self {
            year: time.wYear,
            month: time.wMonth,
            day: time.wDay,
            hour: time.wHour,
            minute: time.wMinute,
            second: time.wSecond,
            milliseconds: time.wMilliseconds,
        }
    }
}

/// Here, as the user's clock shows it. It needs no memory, so a crash can ask too.
#[cfg(windows)]
pub fn local() -> Time {
    // SAFETY: It only returns a value.
    unsafe { GetLocalTime() }.into()
}

/// The same everywhere on earth, and never set back for the winter.
#[cfg(windows)]
pub fn utc() -> Time {
    // SAFETY: It only returns a value.
    unsafe { GetSystemTime() }.into()
}

/// The C library knows the time zone, which the standard library does not. UTC if it
/// cannot tell.
#[cfg(not(windows))]
pub fn local() -> Time {
    let since = since_the_epoch();
    let seconds = libc::time_t::try_from(since.as_secs()).unwrap_or_default();
    let mut place = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: Both pointers are good for the whole call, and `localtime_r` keeps neither.
    // It has filled the whole of `place` when it returns it, and only then is that read.
    // It may be called from any thread. Farpane never changes the environment, from which
    // the time zone comes. GPUI takes a variable out of it as it starts, but glibc reads
    // `TZ` only the first time, and that is when the log opens, before GPUI starts.
    let calendar = unsafe {
        let filled = libc::localtime_r(&seconds, place.as_mut_ptr());
        (!filled.is_null()).then(|| place.assume_init())
    };
    let Some(calendar) = calendar else {
        return since_1970(since);
    };
    let part = |value: libc::c_int| u16::try_from(value).unwrap_or_default();
    Time {
        year: part(calendar.tm_year + 1900),
        month: part(calendar.tm_mon + 1),
        day: part(calendar.tm_mday),
        hour: part(calendar.tm_hour),
        minute: part(calendar.tm_min),
        second: part(calendar.tm_sec),
        milliseconds: part(since.subsec_millis() as libc::c_int),
    }
}

#[cfg(not(windows))]
pub fn utc() -> Time {
    since_1970(since_the_epoch())
}

#[cfg(not(windows))]
fn since_the_epoch() -> std::time::Duration {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap_or_default()
}

/// The calendar as it is used today, which years with a 29 February follow every 400
/// years. It counts in them from a March, so that the added day comes last.
#[cfg(not(windows))]
fn since_1970(since: std::time::Duration) -> Time {
    let seconds = since.as_secs();
    let days = seconds / 86_400 + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * of_year + 2) / 153;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    Time {
        year: year as u16,
        month: month as u16,
        day: (of_year - (153 * from_march + 2) / 5 + 1) as u16,
        hour: (seconds / 3600 % 24) as u16,
        minute: (seconds / 60 % 60) as u16,
        second: (seconds % 60) as u16,
        milliseconds: since.subsec_millis() as u16,
    }
}

/// A day of the calendar, such as 2026-12-27.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day(pub u16, pub u16, pub u16);

impl Day {
    pub fn of(time: Time) -> Self {
        Self(time.year, time.month, time.day)
    }

    /// Whether this is how a day is written here.
    pub fn is_written(text: &str) -> bool {
        text.len() == 10
            && text.bytes().enumerate().all(|(at, byte)| match at {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            })
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self(year, month, day) = self;
        write!(f, "{year:04}-{month:02}-{day:02}")
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Which time zone that is in is the computer's affair.
    #[test]
    fn the_local_time_is_a_time_of_day_within_a_day_of_utc() {
        let date = |time: Time| (time.year, time.month, time.day);
        let day = Duration::from_secs(86_400);
        let before = since_the_epoch();
        let here = local();
        let near = [before - day, before, since_the_epoch() + day];
        assert!(
            near.map(|since| date(since_1970(since)))
                .contains(&date(here))
        );
        assert!(here.hour < 24 && here.minute < 60 && here.second < 61);
        assert!(here.milliseconds < 1000);
    }

    #[test]
    fn days_roll_over_at_midnight_with_leap_years() {
        let day = |seconds| Day::of(since_1970(Duration::from_secs(seconds))).to_string();
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(951_782_399), "2000-02-28");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_798_761_599), "2026-12-31");
        assert_eq!(day(1_798_761_600), "2027-01-01");
        assert_eq!(day(4_107_542_400), "2100-03-01");
        let time = since_1970(Duration::from_millis(86_399_999));
        assert_eq!(
            (time.hour, time.minute, time.second, time.milliseconds),
            (23, 59, 59, 999)
        );
    }
}
