const SECONDS_IN_A_DAY: i64 = 86_400;

/// More days than any history is old, and few enough to never overflow.
const MAX_AGE: i64 = 1_000_000;

/// The moment a search is run at, and the reviewer's distance from UTC then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    seconds: i64,
    utc_offset: i32,
}

impl Now {
    /// `seconds` since 1970 in UTC; `utc_offset` in seconds, positive east of
    /// Greenwich.
    pub const fn new(seconds: i64, utc_offset: i32) -> Self {
        Self {
            seconds,
            utc_offset,
        }
    }
}

/// What `after:` and `before:` take: an age, `3d` or `2w`, or a day,
/// `2026-12-10`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Day {
    Ago {
        days: i64,
    },
    /// Counted from the first day of 1970.
    Dated {
        day: i64,
    },
}

impl Day {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if let Some(count) = text.strip_suffix('d') {
            return age(count, 1);
        }
        if let Some(count) = text.strip_suffix('w') {
            return age(count, 7);
        }
        let mut parts = text.split('-');
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
            return None;
        }
        let (year, month, day) = (digits(year)?, digits(month)?, digits(day)?);
        if !(1..=12).contains(&month) || !(1..=days_in(year, month)).contains(&day) {
            return None;
        }
        Some(Self::Dated {
            day: days_from_civil(year, month, day),
        })
    }

    /// The second it starts at: an age counts back from now, a day starts at
    /// the reviewer's midnight.
    pub(crate) fn start(self, now: Now) -> i64 {
        match self {
            Self::Ago { days } => now.seconds - days * SECONDS_IN_A_DAY,
            Self::Dated { day } => day * SECONDS_IN_A_DAY - i64::from(now.utc_offset),
        }
    }
}

fn age(count: &str, days_each: i64) -> Option<Day> {
    let days = digits(count)?.checked_mul(days_each)?;
    (days <= MAX_AGE).then_some(Day::Ago { days })
}

/// Digits alone: no sign and no blank, which `str::parse` would take.
fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || text.len() > 9 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn days_in(year: i64, month: i64) -> i64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a day of the Gregorian calendar, by counting whole
/// 400-year eras with the year starting in March.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
