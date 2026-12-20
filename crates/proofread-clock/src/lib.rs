use std::sync::Arc;

use gpui_kit::{App, Global};

#[derive(Clone)]
pub struct Clock(Arc<dyn Fn() -> i64 + Send + Sync>);

impl Global for Clock {}

impl Clock {
    pub fn fixed(seconds: i64) -> Self {
        Self(Arc::new(move || seconds))
    }

    pub fn now(cx: &App) -> i64 {
        cx.try_global::<Self>()
            .map_or_else(system_seconds, |clock| (clock.0)())
    }
}

fn system_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub fn relative(now: i64, then: i64) -> String {
    let seconds = now.saturating_sub(then).max(0);
    let (count, unit) = match seconds {
        0..=59 => return "just now".to_owned(),
        60..=3_599 => (seconds / 60, "minute"),
        3_600..=86_399 => (seconds / 3_600, "hour"),
        86_400..=604_799 => (seconds / 86_400, "day"),
        604_800..=2_591_999 => (seconds / 604_800, "week"),
        2_592_000..=31_535_999 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

pub fn describe_time(seconds: u64) -> String {
    let (year, month, day) = civil_date(seconds);
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3_600,
        rest % 3_600 / 60
    )
}

pub fn describe_date(seconds: u64) -> String {
    let (year, month, day) = civil_date(seconds);
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

/// How far the reviewer's clock is from UTC at that time, in seconds and
/// positive to the east.
pub fn local_offset(seconds: i64) -> i32 {
    jiff::Timestamp::from_second(seconds)
        .map_or(0, |at| jiff::tz::TimeZone::system().to_offset(at).seconds())
}

pub fn describe_local_date(seconds: i64) -> String {
    describe_date_in(seconds, jiff::tz::TimeZone::system())
}

fn describe_date_in(seconds: i64, zone: jiff::tz::TimeZone) -> String {
    let Ok(at) = jiff::Timestamp::from_second(seconds) else {
        return describe_date(seconds.max(0) as u64);
    };
    let day = at.to_zoned_datetime(zone);
    format!(
        "{} {} {}",
        day.day(),
        MONTHS[(day.month() - 1) as usize],
        day.year()
    )
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn civil_date(seconds: u64) -> (i64, i64, i64) {
    let days = (seconds / 86_400) as i64;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{describe_date_in, describe_time, relative};

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn an_age_reads_in_its_largest_whole_unit() {
        let ago = |seconds: i64| relative(NOW, NOW - seconds);
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(3_599), "59 minutes ago");
        assert_eq!(ago(3_600), "1 hour ago");
        assert_eq!(ago(86_399), "23 hours ago");
        assert_eq!(ago(86_400), "1 day ago");
        assert_eq!(ago(6 * 86_400), "6 days ago");
        assert_eq!(ago(14 * 86_400), "2 weeks ago");
        assert_eq!(ago(45 * 86_400), "1 month ago");
        assert_eq!(ago(364 * 86_400), "12 months ago");
        assert_eq!(ago(800 * 86_400), "2 years ago");
    }

    #[test]
    fn a_commit_from_the_future_reads_as_just_now() {
        assert_eq!(relative(NOW, NOW + 3 * 86_400), "just now");
    }

    #[test]
    fn times_are_told_in_utc() {
        assert_eq!(describe_time(0), "1970-01-01 00:00 UTC");
        assert_eq!(describe_time(1_709_543_520), "2024-03-04 09:12 UTC");
    }

    #[test]
    fn a_local_day_is_the_day_where_the_reviewer_is() {
        // 23:30 UTC on 9 Dec 2026 is already 10 Dec two hours east, and still
        // 9 Dec five hours west.
        let late = 1_796_859_000;
        let zone = |hours| jiff::tz::TimeZone::fixed(jiff::tz::offset(hours));
        assert_eq!(describe_date_in(late, zone(0)), "9 Dec 2026");
        assert_eq!(describe_date_in(late, zone(2)), "10 Dec 2026");
        assert_eq!(describe_date_in(late, zone(-5)), "9 Dec 2026");
    }
}
