//! Wall-clock helpers used by history timestamps and their local display.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch, or `0` when the clock predates it.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Offset of local time from UTC in seconds, positive east of UTC.
///
/// Reads the system clock twice and rounds to a whole minute so a small gap
/// between the two reads cannot leak into the offset.
pub fn local_utc_offset_seconds() -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

        // SAFETY: the API takes no arguments and returns a plain value struct.
        let local = unsafe { GetLocalTime() };
        // SAFETY: the API takes no arguments and returns a plain value struct.
        let utc = unsafe { GetSystemTime() };
        let difference = system_time_seconds(&local) - system_time_seconds(&utc);
        round_to_minute(difference)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

#[cfg(windows)]
fn system_time_seconds(time: &windows::Win32::Foundation::SYSTEMTIME) -> i64 {
    let days = days_from_civil(time.wYear.into(), time.wMonth.into(), time.wDay.into());
    days * 86_400
        + i64::from(time.wHour) * 3_600
        + i64::from(time.wMinute) * 60
        + i64::from(time.wSecond)
}

/// Round an observed whole-second difference to the nearest minute.
pub(crate) fn round_to_minute(difference: i64) -> i64 {
    (difference + 30).div_euclid(60) * 60
}

/// Days from 1970-01-01 to a proleptic Gregorian calendar date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days_from_the_unix_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2023, 11, 14), 19_675);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
    }

    #[test]
    fn rounds_offsets_to_whole_minutes() {
        assert_eq!(round_to_minute(28_800), 28_800);
        assert_eq!(round_to_minute(-18_000), -18_000);
        assert_eq!(round_to_minute(29), 0);
        assert_eq!(round_to_minute(-1_799), -1_800);
        assert_eq!(round_to_minute(20_701), 20_700);
    }

    #[test]
    fn current_offset_is_a_whole_minute_within_a_day() {
        let offset = local_utc_offset_seconds();
        assert_eq!(offset % 60, 0);
        assert!(offset.abs() <= 14 * 3_600);
        assert!(unix_now() > 1_700_000_000);
    }
}
