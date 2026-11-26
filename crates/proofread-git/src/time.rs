//! Formatting a commit's own timestamp.
//!
//! Git records an author time as seconds since the epoch plus the author's UTC
//! offset. The history and metadata rows show that local wall-clock time, as
//! `git log` does, without pulling in a date-time dependency or reading the
//! machine's clock or timezone.

/// Format a Git timestamp (`seconds` since the epoch, `offset_minutes` east of
/// UTC) as `YYYY-MM-DD HH:MM` in its own offset.
pub(crate) fn format_timestamp(seconds: i64, offset_minutes: i32) -> String {
    let local = seconds.saturating_add(i64::from(offset_minutes) * 60);
    let days = local.div_euclid(86_400);
    let of_day = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        of_day / 3_600,
        (of_day % 3_600) / 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian calendar date.
///
/// Howard Hinnant's `civil_from_days`, valid for every day count Git can
/// record and free of leap-second or timezone semantics.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timestamp_is_shown_in_the_committers_own_timezone() {
        // 2024-03-04T09:12:00Z is 1709543520; at +02:00 the same commit
        // happened at 11:12 local time.
        assert_eq!(format_timestamp(1_709_543_520, 0), "2024-03-04 09:12");
        assert_eq!(format_timestamp(1_709_543_520, 120), "2024-03-04 11:12");
        assert_eq!(format_timestamp(1_709_543_520, -300), "2024-03-04 04:12");
        assert_eq!(format_timestamp(0, 0), "1970-01-01 00:00");
        // A leap day, and the day after a non-leap February.
        assert_eq!(format_timestamp(1_709_164_800, 0), "2024-02-29 00:00");
        assert_eq!(format_timestamp(1_709_251_200, 0), "2024-03-01 00:00");
    }
}
