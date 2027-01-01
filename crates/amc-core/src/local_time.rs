//! Local time zone offsets, with daylight saving time applied at the instant asked about.

/// Local offset east of UTC, in seconds, at the UTC instant `epoch_secs` (daylight saving
/// included). Falls back to UTC where the platform offers no time zone information.
pub fn local_utc_offset_at(epoch_secs: i64) -> i64 {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const std::ffi::c_char,
        }
        unsafe extern "C" {
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
        // SAFETY: `localtime_r` only reads `epoch_secs` and writes the caller-owned `tm`.
        let ptr = unsafe { localtime_r(&epoch_secs, tm.as_mut_ptr()) };
        if ptr.is_null() {
            return 0;
        }
        // SAFETY: a non-null result means `tm` was fully written.
        let tm = unsafe { tm.assume_init() };
        tm.tm_gmtoff as i64
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct SystemTime {
            w_year: u16,
            w_month: u16,
            w_day_of_week: u16,
            w_day: u16,
            w_hour: u16,
            w_minute: u16,
            w_second: u16,
            w_milliseconds: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SystemTimeToTzSpecificLocalTime(
                time_zone: *const std::ffi::c_void,
                universal_time: *const SystemTime,
                local_time: *mut SystemTime,
            ) -> i32;
        }
        let (year, month, day) = civil_from_days(epoch_secs.div_euclid(86_400));
        let Ok(w_year) = u16::try_from(year) else {
            return 0;
        };
        if w_year < 1601 {
            return 0;
        }
        let tod = epoch_secs.rem_euclid(86_400);
        let utc = SystemTime {
            w_year,
            w_month: month as u16,
            w_day_of_week: 0,
            w_day: day as u16,
            w_hour: (tod / 3600) as u16,
            w_minute: (tod % 3600 / 60) as u16,
            w_second: (tod % 60) as u16,
            w_milliseconds: 0,
        };
        let mut local = SystemTime::default();
        // SAFETY: a null time zone selects the active one; both structs are caller-owned.
        let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) };
        if ok == 0 {
            return 0;
        }
        let local_secs = days_from_civil(
            i64::from(local.w_year),
            u32::from(local.w_month),
            u32::from(local.w_day),
        ) * 86_400
            + i64::from(local.w_hour) * 3600
            + i64::from(local.w_minute) * 60
            + i64::from(local.w_second);
        local_secs - epoch_secs
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = epoch_secs;
        0
    }
}

/// The UTC instant of the local wall-clock time `local_secs` (seconds since 1970-01-01 00:00
/// local), using the offset in effect at that instant. A time skipped by a spring-forward
/// change resolves to the same clock reading after the change (02:30 → 03:30); a repeated
/// time after a fall-back change resolves to its later occurrence.
pub fn local_wall_to_utc(local_secs: i64, utc_offset_at: &dyn Fn(i64) -> i64) -> i64 {
    // An offset within a day of the right one; then the offset at that first guess.
    let first = local_secs - utc_offset_at(local_secs);
    let offset = utc_offset_at(first);
    let second = local_secs - offset;
    if utc_offset_at(second) == offset {
        second
    } else {
        // In a spring-forward gap the two guesses straddle the change.
        first.max(second)
    }
}

/// Days since 1970-01-01 to `(year, month 1–12, day 1–31)` (Howard Hinnant's
/// `civil_from_days`).
#[cfg_attr(not(windows), allow(dead_code))]
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `(year, month 1–12, day 1–31)` to days since 1970-01-01 (Howard Hinnant's
/// `days_from_civil`).
#[cfg_attr(not(windows), allow(dead_code))]
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Europe/Oslo in 2027: CET (+1 h), CEST (+2 h) from 2027-03-28 01:00 UTC until
    /// 2027-10-31 01:00 UTC.
    pub(crate) fn oslo_2027(epoch_secs: i64) -> i64 {
        const DST_START: i64 = 1_806_195_600; // 2027-03-28 01:00:00 UTC
        const DST_END: i64 = 1_824_944_400; // 2027-10-31 01:00:00 UTC
        if (DST_START..DST_END).contains(&epoch_secs) {
            7200
        } else {
            3600
        }
    }

    #[test]
    fn civil_days_round_trip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(1_806_195_600 / 86_400), (2027, 3, 28));
        for days in [-800_000, -1, 0, 59, 60, 11_016, 20_819, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn wall_time_uses_the_offset_at_that_instant() {
        // 2027-03-28 09:00 local is CEST: 07:00 UTC.
        let local = days_from_civil(2027, 3, 28) * 86_400 + 9 * 3600;
        assert_eq!(local_wall_to_utc(local, &oslo_2027), local - 7200);
        // 2027-03-27 09:00 local is CET: 08:00 UTC.
        let local = days_from_civil(2027, 3, 27) * 86_400 + 9 * 3600;
        assert_eq!(local_wall_to_utc(local, &oslo_2027), local - 3600);
        // 02:30 does not exist on 2027-03-28: it becomes 03:30 CEST (01:30 UTC).
        let gap = days_from_civil(2027, 3, 28) * 86_400 + 2 * 3600 + 1800;
        assert_eq!(local_wall_to_utc(gap, &oslo_2027), 1_806_195_600 + 1800);
        // 02:30 happens twice on 2027-10-31: the later one, CET (01:30 UTC).
        let repeat = days_from_civil(2027, 10, 31) * 86_400 + 2 * 3600 + 1800;
        assert_eq!(local_wall_to_utc(repeat, &oslo_2027), 1_824_944_400 + 1800);
        assert_eq!(local_wall_to_utc(1234, &|_| 0), 1234);
    }

    #[test]
    fn system_offset_is_plausible() {
        let offset = local_utc_offset_at(1_806_195_600);
        assert!(offset.abs() <= 14 * 3600);
    }
}
