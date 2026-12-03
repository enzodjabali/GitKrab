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

struct Unit {
    name: &'static str,
    seconds: i64,
    until: i64,
}

fn unit_of(elapsed: i64) -> Option<Unit> {
    let (name, seconds, until) = match elapsed {
        ..MINUTE => return None,
        MINUTE..HOUR => ("minute", MINUTE, HOUR),
        HOUR..DAY => ("hour", HOUR, DAY),
        DAY..WEEK => ("day", DAY, WEEK),
        WEEK..MONTH => ("week", WEEK, MONTH),
        MONTH..YEAR => ("month", MONTH, YEAR),
        YEAR.. => ("year", YEAR, i64::MAX),
    };
    Some(Unit {
        name,
        seconds,
        until,
    })
}

pub fn relative_time(now: i64, timestamp: i64) -> String {
    let elapsed = now - timestamp;
    let Some(unit) = unit_of(elapsed) else {
        return "just now".to_string();
    };
    match (elapsed / unit.seconds, unit.name) {
        (1, "hour") => "an hour ago".to_string(),
        (1, name) => format!("a {name} ago"),
        (count, name) => format!("{count} {name}s ago"),
    }
}

pub fn relative_time_changes_at(now: i64, timestamp: i64) -> i64 {
    let elapsed = now - timestamp;
    let changes_after = unit_of(elapsed).map_or(MINUTE, |unit| {
        ((elapsed / unit.seconds + 1) * unit.seconds).min(unit.until)
    });
    timestamp + changes_after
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

    #[test]
    fn tells_how_long_a_relative_time_keeps_reading_the_same() {
        let now = 10 * YEAR;
        let wait = |seconds: i64| relative_time_changes_at(now, now - seconds) - now;

        assert_eq!(wait(5), 55);
        assert_eq!(wait(-30), 90);
        assert_eq!(wait(90), 30);
        assert_eq!(wait(HOUR - 1), 1);
        assert_eq!(wait(5 * HOUR + 10), HOUR - 10);
        assert_eq!(wait(4 * WEEK), 2 * DAY);
        assert_eq!(wait(YEAR - DAY), DAY);
        assert_eq!(wait(3 * YEAR), YEAR);
    }

    #[test]
    fn a_relative_time_reads_differently_exactly_when_announced() {
        let timestamp = 1_000_000;
        for elapsed in [
            -90,
            0,
            59,
            60,
            61,
            HOUR - 1,
            HOUR,
            2 * HOUR + 122,
            DAY - 1,
            6 * DAY + 5,
            29 * DAY,
            MONTH,
            11 * MONTH + 7,
            YEAR - 1,
            4 * YEAR + 3,
        ] {
            let now = timestamp + elapsed;
            let shown = relative_time(now, timestamp);
            let changes_at = relative_time_changes_at(now, timestamp);

            assert!(changes_at > now);
            assert_eq!(relative_time(changes_at - 1, timestamp), shown);
            assert_ne!(relative_time(changes_at, timestamp), shown);
        }
    }
}
