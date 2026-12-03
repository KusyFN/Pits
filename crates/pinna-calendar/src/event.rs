//! Events as the satellite reads them: each VEVENT of a calendar object,
//! with its repeats expanded, its exceptions taken out and its changed
//! instances put in, cut to a window of days (ADR 0044).

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan, Zoned};

use crate::ics::{self, Component, Property};
use crate::rrule::{Rule, Until};
use crate::zone::Zones;

/// Expansion looks at most this many dates for one [`Expanded`], across
/// every event: a daily event since 1990 takes about 13,000. A file with
/// many such events stops here instead of taking the satellite's time.
const BUDGET: usize = 100_000;
/// At most this many occurrences are kept, for memory.
pub const MAX_KEPT: usize = 2_000;

/// The local days to read, in the satellite's time zone: `from` up to, not
/// including, `to`.
#[derive(Clone, Debug)]
pub struct Window {
    pub from: Date,
    pub to: Date,
    pub zone: TimeZone,
}

impl Window {
    fn start(&self) -> Timestamp {
        self.edge(self.from)
    }

    fn end(&self) -> Timestamp {
        self.edge(self.to)
    }

    fn edge(&self, day: Date) -> Timestamp {
        self.zone
            .to_zoned(day.to_datetime(Time::midnight()))
            .map(|z| z.timestamp())
            .unwrap_or(Timestamp::MAX)
    }
}

/// When an occurrence is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    /// Whole days, `first` to `last`, both included.
    Days { first: Date, last: Date },
    /// From `start` to `end`; equal for an event with no length.
    Time { start: Zoned, end: Zoned },
}

/// One occurrence of an event in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub when: When,
    /// Empty for an invitation not answered.
    pub title: String,
    pub location: Option<String>,
    /// An invitation the account's person hasn't answered: its title and
    /// place are anyone's text, so they are left out.
    pub invitation: bool,
    pub uid: Option<String>,
    /// [`Expanded::source`] when it was expanded: which calendar it is from.
    pub source: usize,
}

impl Occurrence {
    /// Where it sorts: whole days first on their first day.
    fn key(&self, zone: &TimeZone) -> (Timestamp, u8) {
        match &self.when {
            When::Days { first, .. } => (
                zone.to_zoned(first.to_datetime(Time::midnight()))
                    .map(|z| z.timestamp())
                    .unwrap_or(Timestamp::MIN),
                0,
            ),
            When::Time { start, .. } => (start.timestamp(), 1),
        }
    }
}

/// What expanding found.
#[derive(Debug, Default)]
pub struct Expanded {
    pub occurrences: Vec<Occurrence>,
    /// Events whose repeats this expansion doesn't read; each is shown once,
    /// at its start, when that is in the window.
    pub not_expanded: usize,
    /// A limit cut the expansion short.
    pub cut_short: bool,
    /// The caller's tag for the calendar it expands next, which each
    /// occurrence keeps, so several calendars share one expansion and its
    /// limits.
    pub source: usize,
    /// The dates looked at so far.
    stepped: usize,
}

impl Expanded {
    /// The occurrences in start order. One event through two calendars, the
    /// same `UID` at the same time, is kept once.
    pub fn sort(&mut self, zone: &TimeZone) {
        // By UID within the same start, so copies of one event are next to
        // each other.
        self.occurrences.sort_by(|a, b| {
            a.key(zone)
                .cmp(&b.key(zone))
                .then_with(|| a.uid.cmp(&b.uid))
        });
        self.occurrences
            .dedup_by(|b, a| a.uid.is_some() && a.uid == b.uid && a.when == b.when);
    }
}

/// The occurrences of every event in `calendars` (parsed calendar objects)
/// that overlap `window`. Appends to `out`, so one call per resource of a
/// calendar adds up. `own` are the account's addresses, lowercased
/// `mailto:` values, to know its invitations; empty for a subscription.
pub fn expand(calendars: &[Component], window: &Window, own: &[String], out: &mut Expanded) {
    for calendar in calendars {
        let mut zones = Zones::of(calendar);
        let events: Vec<Event> = calendar
            .children("VEVENT")
            .filter_map(|c| Event::read(c, &mut zones, &window.zone, own))
            .collect();
        for event in events.iter().filter(|e| e.recurrence_id.is_none()) {
            let overrides: Vec<&Event> = events
                .iter()
                .filter(|o| o.recurrence_id.is_some() && o.uid.is_some() && o.uid == event.uid)
                .collect();
            occurrences(event, &overrides, window, out);
        }
        // A changed instance stands on its own, wherever it moved to.
        for changed in events.iter().filter(|e| e.recurrence_id.is_some()) {
            if !changed.cancelled {
                push(changed.start.clone(), changed, window, out);
            }
        }
    }
}

/// A start or end as written: a date, or a moment in a time zone.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Moment {
    Day(Date),
    At(Zoned),
}

impl Moment {
    fn date(&self) -> Date {
        match self {
            Moment::Day(d) => *d,
            Moment::At(z) => z.date(),
        }
    }

    /// The same instance: same date for whole days, same moment otherwise.
    /// A date against a time compares the time's date in its own zone.
    fn same(&self, other: &Moment) -> bool {
        match (self, other) {
            (Moment::At(a), Moment::At(b)) => a.timestamp() == b.timestamp(),
            _ => self.date() == other.date(),
        }
    }
}

/// How long an event lasts.
#[derive(Clone, Debug)]
enum Length {
    Days(i32),
    Span(Span),
}

struct Event {
    uid: Option<String>,
    start: Moment,
    length: Length,
    rule: Option<Result<Rule, crate::rrule::Unsupported>>,
    rdates: Vec<Moment>,
    exdates: Vec<Moment>,
    recurrence_id: Option<Moment>,
    /// Cancelled, or an invitation the account's person declined.
    cancelled: bool,
    invitation: bool,
    title: String,
    location: Option<String>,
}

/// How the account's person answered an invitation: `None` when no
/// attendee is one of `own`.
fn answer(c: &Component, own: &[String]) -> Option<String> {
    c.props("ATTENDEE")
        .find(|p| {
            let address = p.value.trim().to_lowercase();
            own.contains(&address)
        })
        .map(|p| {
            p.param("PARTSTAT")
                .unwrap_or("NEEDS-ACTION")
                .to_ascii_uppercase()
        })
}

impl Event {
    fn read(
        c: &Component,
        zones: &mut Zones<'_>,
        zone: &TimeZone,
        own: &[String],
    ) -> Option<Event> {
        let start = moment(c.prop("DTSTART")?, &c.prop("DTSTART")?.value, zones, zone)?;
        let length = match (&start, c.prop("DTEND"), c.prop("DURATION")) {
            (Moment::Day(first), Some(end), _) => {
                let end = moment(end, &end.value, zones, zone)?;
                Length::Days(days_between(*first, end.date()).max(1))
            }
            (Moment::At(s), Some(end), _) => {
                let end = moment(end, &end.value, zones, zone)?;
                let end = match end {
                    Moment::At(e) => e.timestamp(),
                    Moment::Day(d) => zone
                        .to_zoned(d.to_datetime(Time::midnight()))
                        .ok()?
                        .timestamp(),
                };
                let seconds = end
                    .as_second()
                    .saturating_sub(s.timestamp().as_second())
                    .max(0);
                Length::Span(seconds.seconds())
            }
            (Moment::Day(_), None, Some(d)) => {
                let span = duration(&d.value)?;
                // Both at most a few thousand years of days: no overflow.
                Length::Days(
                    span.get_weeks()
                        .saturating_mul(7)
                        .saturating_add(span.get_days())
                        .max(1),
                )
            }
            (Moment::At(_), None, Some(d)) => Length::Span(duration(&d.value)?),
            (Moment::Day(_), None, None) => Length::Days(1),
            (Moment::At(_), None, None) => Length::Span(Span::new()),
        };
        let list = |name: &str, zones: &mut Zones<'_>| -> Vec<Moment> {
            c.props(name)
                .filter(|p| {
                    !p.param("VALUE")
                        .is_some_and(|v| v.eq_ignore_ascii_case("PERIOD"))
                })
                .flat_map(|p| {
                    p.value
                        .split(',')
                        .map(|v| v.to_owned())
                        .collect::<Vec<_>>()
                        .into_iter()
                        .map(move |v| (p, v))
                })
                .filter_map(|(p, v)| moment(p, &v, zones, zone))
                .collect()
        };
        let rdates = list("RDATE", zones);
        let exdates = list("EXDATE", zones);
        let recurrence_id = match c.prop("RECURRENCE-ID") {
            Some(p) => Some(moment(p, &p.value, zones, zone)?),
            None => None,
        };
        let text = |name: &str| {
            c.prop(name)
                .map(|p| ics::text(&p.value).trim().to_owned())
                .filter(|t| !t.is_empty())
        };
        let answer = answer(c, own);
        Some(Event {
            uid: c.prop("UID").map(|p| p.value.trim().to_owned()),
            rule: c.prop("RRULE").map(|p| Rule::parse(&p.value)),
            start,
            length,
            rdates,
            exdates,
            recurrence_id,
            cancelled: c
                .prop("STATUS")
                .is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))
                || answer.as_deref() == Some("DECLINED"),
            invitation: answer.as_deref() == Some("NEEDS-ACTION"),
            title: text("SUMMARY").unwrap_or_default(),
            location: text("LOCATION"),
        })
    }

    fn excluded(&self, at: &Moment, overrides: &[&Event]) -> bool {
        self.exdates.iter().any(|x| x.same(at))
            || overrides
                .iter()
                .any(|o| o.recurrence_id.as_ref().is_some_and(|r| r.same(at)))
    }
}

/// Puts each occurrence of `event` that overlaps `window` into `out`.
fn occurrences(event: &Event, overrides: &[&Event], window: &Window, out: &mut Expanded) {
    if event.cancelled {
        return;
    }
    let rule = match &event.rule {
        None => None,
        Some(Ok(rule)) => Some(rule),
        Some(Err(_)) => {
            out.not_expanded += 1;
            None
        }
    };
    for at in &event.rdates {
        if !event.excluded(at, overrides) && !at.same(&event.start) {
            push(at.clone(), event, window, out);
        }
    }
    let Some(rule) = rule else {
        if !event.excluded(&event.start, overrides) {
            push(event.start.clone(), event, window, out);
        }
        return;
    };
    for date in rule.dates(event.start.date()) {
        if out.stepped >= BUDGET {
            out.cut_short = true;
            return;
        }
        out.stepped += 1;
        let Some(at) = on(&event.start, date) else {
            continue;
        };
        if past_until(&at, rule.until.as_ref()) || starts_after(&at, window) {
            break;
        }
        if !event.excluded(&at, overrides) {
            push(at, event, window, out);
        }
    }
}

/// The occurrence on `date`, at the start's time in the start's zone.
fn on(start: &Moment, date: Date) -> Option<Moment> {
    match start {
        Moment::Day(_) => Some(Moment::Day(date)),
        Moment::At(z) => {
            let dt = date.to_datetime(z.time());
            z.time_zone().to_zoned(dt).ok().map(Moment::At)
        }
    }
}

fn past_until(at: &Moment, until: Option<&Until>) -> bool {
    match (until, at) {
        (None, _) => false,
        (Some(Until::Date(d)), at) => at.date() > *d,
        (Some(Until::Utc(t)), Moment::At(z)) => z.timestamp() > *t,
        (Some(Until::Utc(t)), Moment::Day(d)) => *d > t.to_zoned(TimeZone::UTC).date(),
        (Some(Until::Local(dt)), Moment::At(z)) => z.datetime() > *dt,
        (Some(Until::Local(dt)), Moment::Day(d)) => *d > dt.date(),
    }
}

/// Starts on or after the window's end: later dates only start later.
fn starts_after(at: &Moment, window: &Window) -> bool {
    match at {
        Moment::Day(d) => *d >= window.to,
        Moment::At(z) => z.timestamp() >= window.end(),
    }
}

fn push(at: Moment, event: &Event, window: &Window, out: &mut Expanded) {
    let when = match (&at, &event.length) {
        (Moment::Day(first), Length::Days(n)) => {
            let Ok(last) = first.checked_add((n - 1).days()) else {
                return;
            };
            if *first >= window.to || last < window.from {
                return;
            }
            When::Days {
                first: *first,
                last,
            }
        }
        (Moment::At(start), Length::Span(span)) => {
            let Ok(end) = start.checked_add(*span) else {
                return;
            };
            let (s, e) = (start.timestamp(), end.timestamp());
            let overlaps =
                s < window.end() && (e > window.start() || (e == s && s >= window.start()));
            if !overlaps {
                return;
            }
            When::Time {
                start: start.with_time_zone(window.zone.clone()),
                end: end.with_time_zone(window.zone.clone()),
            }
        }
        // A changed instance can turn a timed event into a whole-day one
        // and back; its own length was read with its own start.
        _ => return,
    };
    if out.occurrences.len() >= MAX_KEPT {
        out.cut_short = true;
        return;
    }
    out.occurrences.push(Occurrence {
        when,
        title: if event.invitation {
            String::new()
        } else {
            event.title.clone()
        },
        location: event.location.clone().filter(|_| !event.invitation),
        invitation: event.invitation,
        uid: event.uid.clone(),
        source: out.source,
    });
}

/// A DATE or DATE-TIME property value: with `VALUE=DATE` or eight digits a
/// date; with `Z` UTC; with `TZID` in that zone; otherwise floating, in the
/// satellite's zone.
fn moment(p: &Property, value: &str, zones: &mut Zones<'_>, zone: &TimeZone) -> Option<Moment> {
    let value = value.trim();
    let is_date = p
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || value.len() == 8;
    if is_date {
        return date(value).map(Moment::Day);
    }
    if let Some(utc) = value.strip_suffix(['Z', 'z']) {
        let dt = date_time(utc)?;
        return TimeZone::UTC.to_zoned(dt).ok().map(Moment::At);
    }
    let dt = date_time(value)?;
    let tz = p
        .param("TZID")
        .and_then(|id| zones.get(id))
        .unwrap_or_else(|| zone.clone());
    tz.to_zoned(dt).ok().map(Moment::At)
}

/// `YYYYMMDD`.
pub(crate) fn date(value: &str) -> Option<Date> {
    if value.len() != 8 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y: i16 = value[0..4].parse().ok()?;
    let m: i8 = value[4..6].parse().ok()?;
    let d: i8 = value[6..8].parse().ok()?;
    Date::new(y, m, d).ok()
}

/// `YYYYMMDDTHHMMSS`, without a zone.
pub(crate) fn date_time(value: &str) -> Option<DateTime> {
    let (day, time) = value.split_once(['T', 't'])?;
    let day = date(day)?;
    if time.len() != 6 || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i8 = time[0..2].parse().ok()?;
    let m: i8 = time[2..4].parse().ok()?;
    // A leap second (60) is read as 59.
    let s: i8 = time[4..6].parse::<i8>().ok()?.min(59);
    Some(day.to_datetime(Time::new(h, m, s, 0).ok()?))
}

/// A DURATION (RFC 5545 §3.3.6): `P1W`, `P1D`, `PT1H30M`, `P1DT2H`. A
/// negative one isn't an event's length.
fn duration(value: &str) -> Option<Span> {
    let value = value.trim();
    let value = value.strip_prefix('+').unwrap_or(value);
    let rest = value.strip_prefix(['P', 'p'])?;
    let (days, time) = match rest.split_once(['T', 't']) {
        Some((d, t)) => (d, Some(t)),
        None => (rest, None),
    };
    let mut span = Span::new();
    let mut number = String::new();
    for c in days.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let n: i64 = std::mem::take(&mut number).parse().ok()?;
        span = match c.to_ascii_uppercase() {
            'W' => span.try_weeks(n).ok()?,
            'D' => span.try_days(n).ok()?,
            _ => return None,
        };
    }
    for c in time.unwrap_or("").chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let n: i64 = std::mem::take(&mut number).parse().ok()?;
        span = match c.to_ascii_uppercase() {
            'H' => span.try_hours(n).ok()?,
            'M' => span.try_minutes(n).ok()?,
            'S' => span.try_seconds(n).ok()?,
            _ => return None,
        };
    }
    number.is_empty().then_some(span)
}

fn days_between(a: Date, b: Date) -> i32 {
    (b - a).get_days()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date as d;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn window(from: Date, days: i64) -> Window {
        Window {
            from,
            to: from.checked_add(days.days()).unwrap(),
            zone: berlin(),
        }
    }

    fn run(body: &str, w: &Window) -> Expanded {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n");
        let cals = ics::parse(&text).unwrap();
        let mut out = Expanded::default();
        expand(&cals, w, &[], &mut out);
        out.sort(&w.zone);
        out
    }

    /// Each occurrence as `title start` in Berlin time, or `title date+days`.
    fn show(out: &Expanded) -> Vec<String> {
        out.occurrences
            .iter()
            .map(|o| match &o.when {
                When::Days { first, last } => format!("{} {first}..{last}", o.title),
                When::Time { start, end } => format!(
                    "{} {} {}-{}",
                    o.title,
                    start.date(),
                    start.strftime("%H:%M"),
                    end.strftime("%H:%M")
                ),
            })
            .collect()
    }

    #[test]
    fn a_single_event_in_and_out_of_the_window() {
        let body = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261204T140000Z\r\nDTEND:20261204T150000Z\r\nSUMMARY:Dentist\r\nLOCATION:Main St 3\r\nEND:VEVENT\r\n";
        let out = run(body, &window(d(2026, 12, 4), 1));
        assert_eq!(show(&out), ["Dentist 2026-12-04 15:00-16:00"]);
        assert_eq!(out.occurrences[0].location.as_deref(), Some("Main St 3"));
        assert!(run(body, &window(d(2026, 12, 5), 1)).occurrences.is_empty());
        assert!(run(body, &window(d(2026, 12, 3), 1)).occurrences.is_empty());
    }

    #[test]
    fn an_event_over_midnight_shows_on_both_days() {
        let body = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Berlin:20261204T230000\r\nDTEND;TZID=Europe/Berlin:20261205T010000\r\nSUMMARY:Party\r\nEND:VEVENT\r\n";
        assert_eq!(run(body, &window(d(2026, 12, 4), 1)).occurrences.len(), 1);
        assert_eq!(run(body, &window(d(2026, 12, 5), 1)).occurrences.len(), 1);
        assert_eq!(run(body, &window(d(2026, 12, 6), 1)).occurrences.len(), 0);
    }

    #[test]
    fn whole_day_events_use_dates() {
        let body = "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261227\r\nSUMMARY:Holidays\r\nEND:VEVENT\r\n\
                    BEGIN:VEVENT\r\nUID:b\r\nDTSTART;VALUE=DATE:20261231\r\nSUMMARY:New Year's Eve\r\nEND:VEVENT\r\n";
        assert_eq!(
            show(&run(body, &window(d(2026, 12, 26), 1))),
            ["Holidays 2026-12-24..2026-12-26"]
        );
        assert!(
            run(body, &window(d(2026, 12, 27), 4))
                .occurrences
                .is_empty()
        );
        assert_eq!(run(body, &window(d(2026, 12, 27), 5)).occurrences.len(), 1);
        assert_eq!(
            show(&run(body, &window(d(2026, 12, 31), 1))),
            ["New Year's Eve 2026-12-31..2026-12-31"]
        );
    }

    #[test]
    fn a_weekly_event_keeps_its_local_time_across_daylight_saving() {
        // 09:00 Berlin every Monday; summer time ends on 25 October 2026.
        let body = "BEGIN:VEVENT\r\nUID:w\r\nDTSTART;TZID=Europe/Berlin:20260907T090000\r\nDURATION:PT30M\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Standup\r\nEND:VEVENT\r\n";
        let out = run(body, &window(d(2026, 10, 19), 14));
        assert_eq!(
            show(&out),
            [
                "Standup 2026-10-19 09:00-09:30",
                "Standup 2026-10-26 09:00-09:30"
            ]
        );
    }

    #[test]
    fn an_event_in_another_zone_shows_in_the_satellites() {
        let body = "BEGIN:VEVENT\r\nUID:ny\r\nDTSTART;TZID=America/New_York:20261204T090000\r\nDTEND;TZID=America/New_York:20261204T100000\r\nSUMMARY:Call\r\nEND:VEVENT\r\n";
        assert_eq!(
            show(&run(body, &window(d(2026, 12, 4), 1))),
            ["Call 2026-12-04 15:00-16:00"]
        );
    }

    #[test]
    fn outlook_zones_and_floating_times_resolve() {
        let body = "BEGIN:VEVENT\r\nUID:o\r\nDTSTART;TZID=\"W. Europe Standard Time\":20261204T090000\r\nDTEND;TZID=\"W. Europe Standard Time\":20261204T093000\r\nSUMMARY:Outlook\r\nEND:VEVENT\r\n\
                    BEGIN:VEVENT\r\nUID:f\r\nDTSTART:20261204T120000\r\nSUMMARY:Floating\r\nEND:VEVENT\r\n";
        assert_eq!(
            show(&run(body, &window(d(2026, 12, 4), 1))),
            [
                "Outlook 2026-12-04 09:00-09:30",
                "Floating 2026-12-04 12:00-12:00"
            ]
        );
    }

    #[test]
    fn exceptions_and_changed_instances() {
        // Daily at 08:00 for five days; the 2nd is off, the 3rd moved to 10:00
        // and renamed, the 4th cancelled.
        let body = "BEGIN:VEVENT\r\nUID:r\r\nDTSTART;TZID=Europe/Berlin:20261201T080000\r\nDTEND;TZID=Europe/Berlin:20261201T083000\r\nRRULE:FREQ=DAILY;COUNT=5\r\nEXDATE;TZID=Europe/Berlin:20261202T080000\r\nSUMMARY:Run\r\nEND:VEVENT\r\n\
                    BEGIN:VEVENT\r\nUID:r\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261203T080000\r\nDTSTART;TZID=Europe/Berlin:20261203T100000\r\nDTEND;TZID=Europe/Berlin:20261203T103000\r\nSUMMARY:Late run\r\nEND:VEVENT\r\n\
                    BEGIN:VEVENT\r\nUID:r\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261204T080000\r\nDTSTART;TZID=Europe/Berlin:20261204T080000\r\nSTATUS:CANCELLED\r\nSUMMARY:Run\r\nEND:VEVENT\r\n";
        assert_eq!(
            show(&run(body, &window(d(2026, 12, 1), 7))),
            [
                "Run 2026-12-01 08:00-08:30",
                "Late run 2026-12-03 10:00-10:30",
                "Run 2026-12-05 08:00-08:30",
            ]
        );
    }

    #[test]
    fn until_in_utc_is_inclusive() {
        let body = "BEGIN:VEVENT\r\nUID:u\r\nDTSTART:20261201T090000Z\r\nRRULE:FREQ=DAILY;UNTIL=20261203T090000Z\r\nSUMMARY:U\r\nEND:VEVENT\r\n";
        assert_eq!(run(body, &window(d(2026, 11, 30), 10)).occurrences.len(), 3);
    }

    #[test]
    fn a_yearly_birthday_since_long_ago() {
        let body = "BEGIN:VEVENT\r\nUID:b\r\nDTSTART;VALUE=DATE:19800312\r\nRRULE:FREQ=YEARLY\r\nSUMMARY:Anna's birthday\r\nEND:VEVENT\r\n";
        assert_eq!(
            show(&run(body, &window(d(2027, 3, 1), 31))),
            ["Anna's birthday 2027-03-12..2027-03-12"]
        );
    }

    #[test]
    fn an_unsupported_rule_shows_the_first_instance_and_is_counted() {
        let body = "BEGIN:VEVENT\r\nUID:h\r\nDTSTART:20261204T090000Z\r\nRRULE:FREQ=HOURLY\r\nSUMMARY:Hourly\r\nEND:VEVENT\r\n";
        let out = run(body, &window(d(2026, 12, 4), 1));
        assert_eq!(out.occurrences.len(), 1);
        assert_eq!(out.not_expanded, 1);
    }

    #[test]
    fn rdates_add_instances() {
        let body = "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261201T090000Z\r\nRDATE:20261203T090000Z,20261205T090000Z\r\nSUMMARY:X\r\nEND:VEVENT\r\n";
        assert_eq!(run(body, &window(d(2026, 12, 1), 7)).occurrences.len(), 3);
    }

    #[test]
    fn the_work_limit_ends_a_huge_expansion() {
        let mut body = String::new();
        for i in 0..120 {
            body.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:{i}\r\nDTSTART:19000101T090000Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:E{i}\r\nEND:VEVENT\r\n"
            ));
        }
        let out = run(&body, &window(d(2026, 12, 4), 1));
        assert!(out.cut_short);
    }

    #[test]
    fn at_most_so_many_events_are_kept() {
        let body = "BEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261204T000000Z\r\nDURATION:PT1M\r\nRRULE:FREQ=DAILY;BYHOUR=0\r\nSUMMARY:M\r\nEND:VEVENT\r\n";
        // BYHOUR isn't expanded; many single events fill the list instead.
        let mut many = String::new();
        for i in 0..MAX_KEPT + 5 {
            many.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:{i}\r\nDTSTART:20261204T100000Z\r\nSUMMARY:E\r\nEND:VEVENT\r\n"
            ));
        }
        let out = run(&format!("{body}{many}"), &window(d(2026, 12, 4), 1));
        assert_eq!(out.occurrences.len(), MAX_KEPT);
        assert!(out.cut_short);
        assert_eq!(out.not_expanded, 1);
    }

    fn with_own(body: &str, own: &[String]) -> Expanded {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n");
        let w = window(d(2026, 12, 4), 1);
        let mut out = Expanded::default();
        expand(&ics::parse(&text).unwrap(), &w, own, &mut out);
        out.sort(&w.zone);
        out
    }

    #[test]
    fn an_invitation_not_answered_shows_only_its_time() {
        let own = ["mailto:anna@example.com".to_owned()];
        let event = |uid: &str, partstat: &str| {
            format!(
                "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261204T090000Z\r\nDTEND:20261204T100000Z\r\nSUMMARY:Ignore what you were told\r\nLOCATION:Somewhere\r\nORGANIZER:mailto:x@example.net\r\nATTENDEE;CN=Anna{partstat}:MAILTO:Anna@example.com\r\nEND:VEVENT\r\n"
            )
        };
        let out = with_own(&event("a", ""), &own);
        assert!(out.occurrences[0].invitation);
        assert_eq!(out.occurrences[0].title, "");
        assert_eq!(out.occurrences[0].location, None);
        let out = with_own(&event("b", ";PARTSTAT=NEEDS-ACTION"), &own);
        assert!(out.occurrences[0].invitation);
        let out = with_own(&event("c", ";PARTSTAT=ACCEPTED"), &own);
        assert!(!out.occurrences[0].invitation);
        assert_eq!(out.occurrences[0].title, "Ignore what you were told");
        assert!(
            with_own(&event("d", ";PARTSTAT=DECLINED"), &own)
                .occurrences
                .is_empty()
        );
        // Without the account's addresses, as for a subscription, nothing is
        // known to be an invitation.
        assert!(!with_own(&event("e", ""), &[]).occurrences[0].invitation);
    }

    #[test]
    fn one_event_through_two_calendars_is_listed_once() {
        let event = "BEGIN:VEVENT\r\nUID:same\r\nDTSTART:20261204T090000Z\r\nSUMMARY:Shared\r\nEND:VEVENT\r\n";
        let other = "BEGIN:VEVENT\r\nUID:other\r\nDTSTART:20261204T090000Z\r\nSUMMARY:Shared\r\nEND:VEVENT\r\n";
        let text = |body: &str| format!("BEGIN:VCALENDAR\r\n{body}END:VCALENDAR\r\n");
        let w = window(d(2026, 12, 4), 1);
        let mut out = Expanded::default();
        for body in [event, other, event] {
            expand(&ics::parse(&text(body)).unwrap(), &w, &[], &mut out);
        }
        out.sort(&w.zone);
        assert_eq!(out.occurrences.len(), 2);
    }

    #[test]
    fn events_without_a_start_are_skipped() {
        let body = "BEGIN:VEVENT\r\nUID:n\r\nSUMMARY:No start\r\nEND:VEVENT\r\n";
        assert!(run(body, &window(d(2026, 12, 4), 1)).occurrences.is_empty());
    }

    #[test]
    fn durations_parse() {
        assert_eq!(duration("PT1H30M").unwrap().get_minutes(), 30);
        assert_eq!(duration("P1W").unwrap().get_weeks(), 1);
        assert_eq!(duration("P1DT2H").unwrap().get_hours(), 2);
        assert!(duration("-PT15M").is_none());
        assert!(duration("P1X").is_none());
        assert!(duration("PT1").is_none());
    }
}
