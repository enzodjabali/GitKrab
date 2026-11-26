use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, TimeZone};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const MONTH: i64 = 30 * DAY;
const YEAR: i64 = 365 * DAY;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

pub fn local_date_time(timestamp: i64) -> String {
    format_date_time(&Local, timestamp)
}

fn format_date_time<Zone: TimeZone>(zone: &Zone, timestamp: i64) -> String
where
    Zone::Offset: std::fmt::Display,
{
    match DateTime::from_timestamp(timestamp, 0) {
        Some(moment) => moment
            .with_timezone(zone)
            .format("%-d %b %Y, %H:%M")
            .to_string(),
        None => String::new(),
    }
}

pub fn relative_time(now: i64, timestamp: i64) -> String {
    let elapsed = now - timestamp;
    if elapsed < MINUTE {
        return "just now".to_string();
    }
    let (count, unit) = if elapsed < HOUR {
        (elapsed / MINUTE, "minute")
    } else if elapsed < DAY {
        (elapsed / HOUR, "hour")
    } else if elapsed < WEEK {
        (elapsed / DAY, "day")
    } else if elapsed < MONTH {
        (elapsed / WEEK, "week")
    } else if elapsed < YEAR {
        (elapsed / MONTH, "month")
    } else {
        (elapsed / YEAR, "year")
    };
    match (count, unit) {
        (1, "hour") => "an hour ago".to_string(),
        (1, unit) => format!("a {unit} ago"),
        (count, unit) => format!("{count} {unit}s ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dates_in_the_given_time_zone() {
        let paris_summer = chrono::FixedOffset::east_opt(2 * 3600).unwrap();

        assert_eq!(
            format_date_time(&paris_summer, 1_785_139_680),
            "27 Jul 2026, 10:08"
        );
        assert_eq!(format_date_time(&chrono::Utc, 0), "1 Jan 1970, 00:00");
    }

    #[test]
    fn describes_how_long_ago_something_happened() {
        let now = 10 * YEAR;
        let ago = |seconds: i64| relative_time(now, now - seconds);

        assert_eq!(ago(5), "just now");
        assert_eq!(ago(-30), "just now");
        assert_eq!(ago(90), "a minute ago");
        assert_eq!(ago(45 * MINUTE), "45 minutes ago");
        assert_eq!(ago(HOUR), "an hour ago");
        assert_eq!(ago(5 * HOUR), "5 hours ago");
        assert_eq!(ago(DAY), "a day ago");
        assert_eq!(ago(5 * DAY), "5 days ago");
        assert_eq!(ago(2 * WEEK), "2 weeks ago");
        assert_eq!(ago(MONTH), "a month ago");
        assert_eq!(ago(7 * MONTH), "7 months ago");
        assert_eq!(ago(3 * YEAR), "3 years ago");
    }
}
