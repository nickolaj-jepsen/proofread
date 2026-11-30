//! Where the window learns what time it is.
//!
//! Relative times ("5 minutes ago") are read against one clock, held as a
//! global, so a test can hold the moment still and assert the words a reviewer
//! reads. Without one the system clock answers.

use std::sync::Arc;

use gpui_kit::{App, Global};

/// The moment relative times are measured from.
#[derive(Clone)]
pub struct Clock(Arc<dyn Fn() -> i64 + Send + Sync>);

impl Global for Clock {}

impl Clock {
    /// A clock that always reads `seconds` since the Unix epoch.
    pub fn fixed(seconds: i64) -> Self {
        Self(Arc::new(move || seconds))
    }

    /// The seconds since the Unix epoch the window should measure from.
    pub(crate) fn now(cx: &App) -> i64 {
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

/// How long ago `then` was, in the words a reviewer reads.
///
/// A moment ahead of `now` (a clock that disagrees with the author's) reads as
/// "just now" rather than as a time in the future.
pub(crate) fn relative(now: i64, then: i64) -> String {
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

#[cfg(test)]
mod tests {
    use super::relative;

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
}
