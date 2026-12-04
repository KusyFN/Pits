//! When a reminder comes due (ADR 0047): a local date and time in the
//! satellite's zone, and the days a repeat falls on. Pure functions, no state
//! and no files, so the rules can be tested without a clock.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;

use super::Repeat;

/// The instant a local time comes due. A time that a change of clocks skips
/// comes due the length of the gap later, and one that occurs twice comes due
/// the first time: RFC 5545's rule, which jiff calls `compatible`.
pub fn due(at: DateTime, tz: &TimeZone) -> Timestamp {
    // Only a time beyond jiff's range fails; it then never comes due.
    tz.to_ambiguous_zoned(at)
        .compatible()
        .map_or(Timestamp::MAX, |zoned| zoned.timestamp())
}

/// The local date `now` falls on in `tz`.
pub fn today(now: Timestamp, tz: &TimeZone) -> Date {
    tz.to_datetime(now).date()
}

/// `at`'s time of day on `day`.
fn on(day: Date, at: DateTime) -> DateTime {
    day.at(at.hour(), at.minute(), 0, 0)
}

/// The first time on or after `from` whose day `repeat` includes, that comes
/// due after `now`. `at` gives the time of day.
fn first_after(
    at: DateTime,
    from: Date,
    repeat: Repeat,
    now: Timestamp,
    tz: &TimeZone,
) -> DateTime {
    let mut day = from;
    loop {
        let candidate = on(day, at);
        if repeat.includes(day.weekday()) && due(candidate, tz) > now {
            return candidate;
        }
        day = next_day(day);
    }
}

/// The next time of a repeating reminder that comes due after `now`, given
/// its time of day in `at` and the first day it may fall on: `at`'s own date,
/// or today when `at` is behind.
pub fn after(at: DateTime, now: Timestamp, tz: &TimeZone, repeat: Repeat) -> DateTime {
    // A reminder that is far behind would otherwise walk every day since.
    let from = at.date().max(today(now, tz));
    first_after(at, from, repeat, now, tz)
}

/// The latest time of a repeating reminder that is due at or before `now`,
/// searching back over the last eight days. A repeat includes at least one
/// day in any week, so this always finds one when `at` is due.
pub fn latest_at_or_before(
    at: DateTime,
    repeat: Repeat,
    now: Timestamp,
    tz: &TimeZone,
) -> Option<DateTime> {
    let mut day = today(now, tz);
    for _ in 0..8 {
        let candidate = on(day, at);
        if repeat.includes(day.weekday()) && due(candidate, tz) <= now {
            return Some(candidate);
        }
        day = previous_day(day);
    }
    None
}

/// The time a new reminder starts at: for a repeat, the first included day on
/// or after its date that comes due after `now`; a one-off stays as it is.
pub fn first(at: DateTime, now: Timestamp, tz: &TimeZone, repeat: Repeat) -> DateTime {
    match repeat {
        Repeat::Once => at,
        repeat => after(at, now, tz, repeat),
    }
}

fn next_day(day: Date) -> Date {
    // Dates stay within jiff's range for any reminder a person can set.
    day.tomorrow().expect("a date in jiff's range")
}

fn previous_day(day: Date) -> Date {
    day.yesterday().expect("a date in jiff's range")
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::Weekday;

    fn civil(text: &str) -> DateTime {
        text.parse().unwrap()
    }

    #[test]
    fn a_day_names_its_weekdays() {
        let weekdays = Repeat::Weekdays;
        assert!(weekdays.includes(Weekday::Friday));
        assert!(!weekdays.includes(Weekday::Saturday));
        assert!(Repeat::Weekends.includes(Weekday::Sunday));
        assert!(!Repeat::Weekends.includes(Weekday::Monday));
        let mon_wed = Repeat::Days(0b0000_0101);
        assert!(mon_wed.includes(Weekday::Monday));
        assert!(mon_wed.includes(Weekday::Wednesday));
        assert!(!mon_wed.includes(Weekday::Tuesday));
    }

    #[test]
    fn the_next_occurrence_skips_days_the_repeat_leaves_out() {
        let utc = TimeZone::UTC;
        // Friday 4 December 2026, 19:00 UTC: weekdays at 18:00 next come up on Monday.
        let now: Timestamp = "2026-12-04T19:00:00Z".parse().unwrap();
        let at = civil("2026-12-04T18:00");
        assert_eq!(
            after(at, now, &utc, Repeat::Weekdays),
            civil("2026-12-07T18:00")
        );
        assert_eq!(
            after(at, now, &utc, Repeat::Weekends),
            civil("2026-12-05T18:00")
        );
    }

    #[test]
    fn a_time_behind_comes_forward_to_the_latest_occurrence() {
        let utc = TimeZone::UTC;
        // Daily at 08:00, a week off: the latest one due is today's.
        let now: Timestamp = "2026-12-12T10:00:00Z".parse().unwrap();
        let at = civil("2026-12-05T08:00");
        assert_eq!(
            latest_at_or_before(at, Repeat::Daily, now, &utc),
            Some(civil("2026-12-12T08:00"))
        );
        // A weekly repeat on Mondays only, searched back from a Sunday.
        let monday = Repeat::Days(0b0000_0001);
        let sunday: Timestamp = "2026-12-13T10:00:00Z".parse().unwrap();
        assert_eq!(
            latest_at_or_before(at, monday, sunday, &utc),
            Some(civil("2026-12-07T08:00"))
        );
    }

    #[test]
    fn a_gap_moves_a_time_later_by_the_gap() {
        // Central European time: clocks jump from 02:00 to 03:00 on 29 March 2026.
        let cet = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(
            due(civil("2026-03-29T02:30"), &cet),
            "2026-03-29T01:30:00Z".parse::<Timestamp>().unwrap()
        );
    }

    #[test]
    fn a_fold_takes_the_first_time() {
        // Clocks fall back from 03:00 to 02:00 on 25 October 2026: 02:30 occurs twice.
        let cet = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(
            due(civil("2026-10-25T02:30"), &cet),
            "2026-10-25T00:30:00Z".parse::<Timestamp>().unwrap()
        );
    }
}
