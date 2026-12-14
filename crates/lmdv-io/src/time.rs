//! The process's local calendar date and wall clock (X-14, OI-104, OI-229).
//!
//! Both helpers convert the same UTC instant through the platform's current
//! time zone: `localtime_r` on Unix and `SystemTimeToTzSpecificLocalTime` on
//! Windows (daylight saving follows the zone's own rules). No crate is added:
//! `libc` is already the Unix target dependency and `windows-sys` is already a
//! Windows one. A platform without time-zone data returns `None`, so the caller
//! can keep the UTC value instead of guessing an offset.
//!
//! [`local_civil_date`] names the user's day for the export header;
//! [`local_time_of_day`] names the user's clock for the tab hover card's
//! "Modified" line (OI-229). [`time_of_day_at`] is the pure conversion behind
//! them, so a fixed timestamp can be pinned to any offset in a test.

/// One local civil instant: the calendar date and the wall clock together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalCivil {
    /// The local year.
    pub year: i64,
    /// The local month, 1–12.
    pub month: u32,
    /// The local day of the month, 1–31.
    pub day: u32,
    /// The local hour, 0–23.
    pub hour: u32,
    /// The local minute, 0–59.
    pub minute: u32,
    /// The local second, 0–59 (60 only for a leap second).
    pub second: u32,
}

/// The local calendar date `(year, month, day)` for `unix_secs`.
///
/// The export header names the user's day, not UTC's: a print at 23:30 must not
/// be dated tomorrow. `None` when the platform has no time-zone data (the
/// caller keeps the UTC date). Available at the crate root as well for
/// compatibility with the pre-module API.
pub fn local_civil_date(unix_secs: u64) -> Option<(i64, u32, u32)> {
    local_civil(unix_secs).map(|civil| (civil.year, civil.month, civil.day))
}

/// The local time of day `(hour, minute, second)` for `unix_secs`.
///
/// The tab hover card uses this instead of `unix_secs % 86_400`, which is the
/// UTC clock: a file saved at 10:30 UTC says 11:30 in CET (OI-229). `None` on a
/// platform without time-zone data.
pub fn local_time_of_day(unix_secs: u64) -> Option<(u32, u32, u32)> {
    local_civil(unix_secs).map(|civil| (civil.hour, civil.minute, civil.second))
}

/// The pure clock conversion for one explicit UTC offset, in seconds.
///
/// This is the arithmetic shared by the platform helpers and the fixed-offset
/// tests; a negative offset works because [`i64::rem_euclid`] keeps the result
/// in `0..86_400`. It does not consult the process's time zone.
pub fn time_of_day_at(unix_secs: u64, utc_offset_secs: i64) -> (u32, u32, u32) {
    let shifted = (unix_secs.min(i64::MAX as u64) as i64).saturating_add(utc_offset_secs);
    let within = shifted.rem_euclid(86_400);
    ((within / 3_600) as u32, ((within % 3_600) / 60) as u32, (within % 60) as u32)
}

#[cfg(unix)]
fn local_civil(unix_secs: u64) -> Option<LocalCivil> {
    let time = unix_secs.min(i64::MAX as u64) as libc::time_t;
    // SAFETY: `time` and `tm` are valid for the call; `localtime_r` only writes
    // through `tm` and reads the process's time zone.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { libc::localtime_r(&time, &mut tm) };
    if filled.is_null() {
        return None;
    }
    Some(LocalCivil {
        year: i64::from(tm.tm_year) + 1900,
        month: u32::try_from(tm.tm_mon + 1).ok()?,
        day: u32::try_from(tm.tm_mday).ok()?,
        hour: u32::try_from(tm.tm_hour).ok()?,
        minute: u32::try_from(tm.tm_min).ok()?,
        second: u32::try_from(tm.tm_sec).ok()?,
    })
}

#[cfg(windows)]
fn local_civil(unix_secs: u64) -> Option<LocalCivil> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SystemTimeToTzSpecificLocalTime(
            time_zone: *const std::ffi::c_void,
            universal: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
    }

    let (year, month, day) = civil_from_days((unix_secs / 86_400) as i64);
    if !(1601..=30_827).contains(&year) {
        return None;
    }
    let rest = unix_secs % 86_400;
    let utc = SystemTime {
        year: year as u16,
        month: month as u16,
        day: day as u16,
        hour: (rest / 3_600) as u16,
        minute: ((rest / 60) % 60) as u16,
        second: (rest % 60) as u16,
        ..SystemTime::default()
    };
    let mut local = SystemTime::default();
    // SAFETY: both SYSTEMTIME values are initialized and live for the call;
    // a null time-zone pointer means the current zone, as documented.
    let converted = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) };
    (converted != 0).then(|| LocalCivil {
        year: i64::from(local.year),
        month: u32::from(local.month),
        day: u32::from(local.day),
        hour: u32::from(local.hour),
        minute: u32::from(local.minute),
        second: u32::from(local.second),
    })
}

/// A proleptic Gregorian date from days since 1970-01-01 (Howard Hinnant's
/// `civil_from_days`), used only by the Windows conversion above.
#[cfg(windows)]
fn civil_from_days(days: i64) -> (i64, usize, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as usize;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(not(any(unix, windows)))]
fn local_civil(_unix_secs: u64) -> Option<LocalCivil> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-14T10:30:00Z: the timestamp the tab-card test also pins.
    const FIXED: u64 = 1_797_244_200;

    #[test]
    fn a_fixed_timestamp_follows_its_explicit_utc_offset() {
        assert_eq!(time_of_day_at(FIXED, 0), (10, 30, 0), "10:30 UTC");
        assert_eq!(time_of_day_at(FIXED, 3_600), (11, 30, 0), "11:30 in CET");
        assert_eq!(time_of_day_at(FIXED, -18_000), (5, 30, 0), "05:30 in EST");
        assert_eq!(time_of_day_at(FIXED, 14 * 3_600), (0, 30, 0), "the next day's 00:30");
        assert_eq!(time_of_day_at(FIXED, -11 * 3_600), (23, 30, 0), "the previous day's 23:30");
    }

    #[test]
    fn the_local_clock_is_a_real_time_of_day() {
        let Some((hour, minute, second)) = local_time_of_day(FIXED) else {
            // No time-zone data on this target: the caller keeps the UTC date.
            return;
        };
        assert!(hour < 24, "{hour}");
        assert!(minute < 60, "{minute}");
        assert!(second < 60, "{second}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_local_clock_uses_localtime_rs_zone_not_the_utc_clock() {
        // Ask libc for the zone's own offset at this instant, then check the
        // helper agrees with the pure conversion under that same offset. This
        // fails if the helper ever falls back to `unix_secs % 86_400`.
        let time = FIXED as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        assert!(!unsafe { libc::localtime_r(&time, &mut tm) }.is_null());
        let offset = tm.tm_gmtoff as i64;
        assert_eq!(local_time_of_day(FIXED), Some(time_of_day_at(FIXED, offset)));
    }

    #[test]
    fn the_local_date_is_a_real_calendar_day_next_to_utc() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let Some((year, month, day)) = local_civil_date(now) else {
            // No time-zone data: the caller keeps the UTC date.
            return;
        };
        assert!((2024..=2100).contains(&year), "{year}");
        assert!((1..=12).contains(&month), "{month}");
        assert!((1..=31).contains(&day), "{day}");
        // A user's day is at most one day away from the UTC day.
        let (utc_year, utc_month, utc_day) = civil_days((now / 86_400) as i64);
        let delta = days_from_civil(year, month, day) - days_from_civil(utc_year, utc_month, utc_day);
        assert!((-1..=1).contains(&delta), "the local day is within one day of UTC, got {delta}");
    }

    /// A test copy of the date arithmetic: the UTC day for `days` since the
    /// epoch.
    fn civil_days(days: i64) -> (i64, u32, u32) {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let year = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        (if month <= 2 { year + 1 } else { year }, month, day)
    }

    /// A test copy of the inverse of `civil_days`.
    fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
        let era = if year >= 0 { year } else { year - 399 } / 400;
        let yoe = year - era * 400;
        let month = i64::from(month);
        let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }
}
