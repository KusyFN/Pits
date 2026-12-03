//! The event `add_event` writes (ADR 0044): a plain VEVENT with its start
//! and end in UTC, so it needs no VTIMEZONE, and no attendees or alarm, so
//! the server sends no invitation and the event rings nowhere.

use jiff::civil::Date;
use jiff::{Timestamp, ToSpan, Zoned};

use crate::ics::{Component, escape, fold};

/// When a new event is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewWhen {
    /// One whole day.
    Day(Date),
    /// From `start`, for `minutes`.
    At { start: Zoned, minutes: i64 },
}

/// The calendar object for a new event.
pub fn new_event(uid: &str, title: &str, when: &NewWhen, now: Timestamp) -> String {
    let utc = |t: Timestamp| t.strftime("%Y%m%dT%H%M%SZ").to_string();
    let day = |d: Date| d.strftime("%Y%m%d").to_string();
    let (start, end) = match when {
        NewWhen::Day(d) => {
            let next = d.checked_add(1.day()).unwrap_or(*d);
            (
                format!("DTSTART;VALUE=DATE:{}", day(*d)),
                format!("DTEND;VALUE=DATE:{}", day(next)),
            )
        }
        NewWhen::At { start, minutes } => {
            let end = start
                .timestamp()
                .checked_add((*minutes).minutes())
                .unwrap_or(start.timestamp());
            (
                format!("DTSTART:{}", utc(start.timestamp())),
                format!("DTEND:{}", utc(end)),
            )
        }
    };
    let lines = [
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        "PRODID:-//Pinna//Pinna//EN".to_owned(),
        "CALSCALE:GREGORIAN".to_owned(),
        "BEGIN:VEVENT".to_owned(),
        format!("UID:{uid}"),
        format!("DTSTAMP:{}", utc(now)),
        start,
        end,
        format!("SUMMARY:{}", escape(title)),
        "END:VEVENT".to_owned(),
        "END:VCALENDAR".to_owned(),
    ];
    lines.iter().map(|l| fold(l)).collect()
}

/// A subscription's own name: `X-WR-CALNAME`, which Google, Apple and
/// Outlook write.
pub fn calendar_name(calendars: &[Component]) -> Option<String> {
    calendars
        .iter()
        .find_map(|c| c.prop("X-WR-CALNAME"))
        .map(|p| crate::ics::text(&p.value).trim().to_owned())
        .filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Expanded, When, Window, expand};
    use crate::ics::parse;
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    #[test]
    fn a_timed_event_reads_back_as_written() {
        let start = date(2026, 12, 4)
            .at(15, 0, 0, 0)
            .to_zoned(berlin())
            .unwrap();
        let now: Timestamp = "2026-12-03T10:00:00Z".parse().unwrap();
        let text = new_event(
            "pinna-1",
            "Dentist, then lunch; ok",
            &NewWhen::At { start, minutes: 45 },
            now,
        );
        assert!(text.contains("DTSTART:20261204T140000Z\r\n"));
        assert!(text.contains("DTEND:20261204T144500Z\r\n"));
        assert!(text.contains("SUMMARY:Dentist\\, then lunch\\; ok\r\n"));
        assert!(text.contains("DTSTAMP:20261203T100000Z\r\n"));
        let window = Window {
            from: date(2026, 12, 4),
            to: date(2026, 12, 5),
            zone: berlin(),
        };
        let mut out = Expanded::default();
        expand(&parse(&text).unwrap(), &window, &[], &mut out);
        assert_eq!(out.occurrences.len(), 1);
        assert_eq!(out.occurrences[0].title, "Dentist, then lunch; ok");
        let When::Time { start, end } = &out.occurrences[0].when else {
            panic!()
        };
        assert_eq!(start.strftime("%H:%M").to_string(), "15:00");
        assert_eq!(end.strftime("%H:%M").to_string(), "15:45");
    }

    #[test]
    fn a_whole_day_event_lasts_its_day() {
        let now: Timestamp = "2026-12-03T10:00:00Z".parse().unwrap();
        let text = new_event("pinna-2", "Holiday", &NewWhen::Day(date(2026, 12, 31)), now);
        assert!(text.contains("DTSTART;VALUE=DATE:20261231\r\n"));
        assert!(text.contains("DTEND;VALUE=DATE:20270101\r\n"));
    }

    #[test]
    fn a_subscription_names_itself() {
        let cal = parse("BEGIN:VCALENDAR\r\nX-WR-CALNAME:Holidays in Germany\r\nEND:VCALENDAR\r\n")
            .unwrap();
        assert_eq!(calendar_name(&cal).as_deref(), Some("Holidays in Germany"));
        assert_eq!(
            calendar_name(&parse("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").unwrap()),
            None
        );
    }
}
