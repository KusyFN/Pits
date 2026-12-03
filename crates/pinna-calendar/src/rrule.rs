//! Repeating events (RFC 5545 §3.3.10, ADR 0044): an `RRULE` read and expanded into
//! the dates it repeats on.
//!
//! An event's start time is the same on each date: rules that set the hour,
//! minute or second, and rules that repeat more often than daily, are
//! refused as [`Unsupported`], as are `BYWEEKNO` and `BYYEARDAY`. Personal
//! calendars rarely use them; an event with such a rule is shown once, at its
//! start, and counted as not expanded.

use jiff::ToSpan;
use jiff::civil::{Date, DateTime, Weekday};

/// A rule this expansion doesn't support, or a malformed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsupported;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Where a rule stops, as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// A date: the last date it may fall on.
    Date(Date),
    /// A local date and time, in the event's own time zone.
    Local(DateTime),
    /// A UTC date and time (`...Z`).
    Utc(jiff::Timestamp),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: i32,
    pub count: Option<u32>,
    pub until: Option<Until>,
    /// The weekdays, each with its ordinal (`2MO`, `-1FR`) or 0 for every one.
    pub by_day: Vec<(i8, Weekday)>,
    pub by_month_day: Vec<i8>,
    pub by_month: Vec<i8>,
    pub by_set_pos: Vec<i32>,
    pub week_start: Weekday,
}

/// At most this many periods (days, weeks, months or years) are looked at.
/// A rule that matches no date, such as the 30th of February, stops here.
const MAX_PERIODS: i32 = 50_000;

impl Rule {
    pub fn parse(value: &str) -> Result<Self, Unsupported> {
        let mut freq = None;
        let mut rule = Rule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            by_set_pos: Vec::new(),
            week_start: Weekday::Monday,
        };
        for part in value.trim().split(';').filter(|p| !p.is_empty()) {
            let (key, val) = part.split_once('=').ok_or(Unsupported)?;
            let val = val.trim();
            match key.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match val.to_ascii_uppercase().as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return Err(Unsupported),
                    })
                }
                "INTERVAL" => {
                    rule.interval = val.parse().map_err(|_| Unsupported)?;
                    if !(1..=10_000).contains(&rule.interval) {
                        return Err(Unsupported);
                    }
                }
                "COUNT" => rule.count = Some(val.parse().map_err(|_| Unsupported)?),
                "UNTIL" => rule.until = Some(until(val).ok_or(Unsupported)?),
                "BYDAY" => {
                    rule.by_day = list(val, |d| {
                        let d = d.trim();
                        let split = d.len().checked_sub(2)?;
                        let (n, wd) = (d.get(..split)?, d.get(split..)?);
                        let n: i8 = if n.is_empty() { 0 } else { n.parse().ok()? };
                        (-53..=53).contains(&n).then_some(())?;
                        Some((n, weekday(wd)?))
                    })?
                }
                "BYMONTHDAY" => {
                    rule.by_month_day = list(val, |d| {
                        let d: i8 = d.trim().parse().ok()?;
                        (d != 0 && (-31..=31).contains(&d)).then_some(d)
                    })?
                }
                "BYMONTH" => {
                    rule.by_month = list(val, |m| {
                        let m: i8 = m.trim().parse().ok()?;
                        (1..=12).contains(&m).then_some(m)
                    })?
                }
                "BYSETPOS" => {
                    rule.by_set_pos = list(val, |p| {
                        let p: i32 = p.trim().parse().ok()?;
                        (p != 0 && (-366..=366).contains(&p)).then_some(p)
                    })?
                }
                "WKST" => rule.week_start = weekday(val).ok_or(Unsupported)?,
                // Rules that move the time, or count weeks or days of the year.
                "BYHOUR" | "BYMINUTE" | "BYSECOND" | "BYWEEKNO" | "BYYEARDAY" => {
                    return Err(Unsupported);
                }
                // Extensions (RSCALE, SKIP) change the meaning; refuse them.
                _ => return Err(Unsupported),
            }
        }
        rule.freq = freq.ok_or(Unsupported)?;
        if rule.count.is_some() && rule.until.is_some() {
            return Err(Unsupported);
        }
        Ok(rule)
    }

    /// The dates the rule repeats on from `start`, in order: `start` first,
    /// as RFC 5545 makes DTSTART the first instance, then each later date
    /// the rule gives, up to `COUNT`. `UNTIL` is left to the caller, which
    /// knows the time of day.
    pub fn dates(&self, start: Date) -> Dates<'_> {
        Dates {
            rule: self,
            start,
            period: 0,
            buffer: Vec::new(),
            produced: 0,
            done: false,
        }
    }

    /// The candidate dates of period `k`, sorted, before BYSETPOS.
    fn period(&self, start: Date, k: i32) -> Option<Vec<Date>> {
        let step = k.checked_mul(self.interval)?;
        let mut out = match self.freq {
            Freq::Daily => {
                let day = start.checked_add(i64::from(step).days()).ok()?;
                let keep = self.month_ok(day)
                    && (self.by_month_day.is_empty() || self.month_day_ok(day))
                    && (self.by_day.is_empty() || self.weekday_ok(day));
                if keep { vec![day] } else { Vec::new() }
            }
            Freq::Weekly => {
                let first = week_start(start, self.week_start)
                    .checked_add(i64::from(step).weeks())
                    .ok()?;
                let days: Vec<Weekday> = if self.by_day.is_empty() {
                    vec![start.weekday()]
                } else {
                    self.by_day.iter().map(|(_, wd)| *wd).collect()
                };
                days.into_iter()
                    .filter_map(|wd| {
                        let offset = wd.since(self.week_start);
                        first.checked_add(i64::from(offset).days()).ok()
                    })
                    .filter(|d| self.month_ok(*d))
                    .collect()
            }
            Freq::Monthly => {
                let first = start.first_of_month().checked_add(step.months()).ok()?;
                if self.month_ok(first) {
                    self.in_month(first, start)
                } else {
                    Vec::new()
                }
            }
            Freq::Yearly => {
                let year = i32::from(start.year()).checked_add(step)?;
                let year = i16::try_from(year).ok()?;
                Date::new(year, 1, 1).ok()?;
                self.in_year(year, start)
            }
        };
        out.sort();
        out.dedup();
        Some(self.set_pos(out))
    }

    /// The dates of one month, for a monthly rule or a yearly one with
    /// BYMONTH.
    fn in_month(&self, first: Date, start: Date) -> Vec<Date> {
        if !self.by_month_day.is_empty() {
            return month_days(first, &self.by_month_day)
                .filter(|d| self.by_day.is_empty() || self.weekday_ok(*d))
                .collect();
        }
        if !self.by_day.is_empty() {
            let mut out = Vec::new();
            for &(n, wd) in &self.by_day {
                if n == 0 {
                    out.extend(every_weekday(first, first.last_of_month(), wd));
                } else if let Ok(d) = first.nth_weekday_of_month(n, wd) {
                    out.push(d);
                }
            }
            return out;
        }
        Date::new(first.year(), first.month(), start.day())
            .ok()
            .into_iter()
            .collect()
    }

    fn in_year(&self, year: i16, start: Date) -> Vec<Date> {
        let months: Vec<i8> = if !self.by_month.is_empty() {
            self.by_month.clone()
        } else if !self.by_month_day.is_empty() {
            (1..=12).collect()
        } else if !self.by_day.is_empty() {
            // Weekdays counted across the whole year. `nth_weekday` counts
            // from the day after (or before) the date it starts from.
            let before = Date::new(year, 1, 1).expect("checked").yesterday().ok();
            let after = Date::new(year, 12, 31).expect("checked").tomorrow().ok();
            let (Some(before), Some(after)) = (before, after) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for &(n, wd) in &self.by_day {
                let found = match n {
                    0 => {
                        let first = before.tomorrow().expect("checked");
                        let last = after.yesterday().expect("checked");
                        out.extend(every_weekday(first, last, wd));
                        continue;
                    }
                    n if n > 0 => before.nth_weekday(i32::from(n), wd).ok(),
                    n => after.nth_weekday(i32::from(n), wd).ok(),
                };
                out.extend(found.filter(|d| d.year() == year));
            }
            return out;
        } else {
            vec![start.month()]
        };
        let mut out = Vec::new();
        for month in months {
            let Ok(first) = Date::new(year, month, 1) else {
                continue;
            };
            out.extend(self.in_month(first, start));
        }
        out
    }

    fn set_pos(&self, dates: Vec<Date>) -> Vec<Date> {
        if self.by_set_pos.is_empty() {
            return dates;
        }
        let len = dates.len() as i32;
        let mut out: Vec<Date> = self
            .by_set_pos
            .iter()
            .filter_map(|&p| {
                let i = if p > 0 { p - 1 } else { len + p };
                usize::try_from(i).ok().and_then(|i| dates.get(i).copied())
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn month_ok(&self, d: Date) -> bool {
        self.by_month.is_empty() || self.by_month.contains(&d.month())
    }

    fn month_day_ok(&self, d: Date) -> bool {
        let last = d.days_in_month();
        self.by_month_day
            .iter()
            .any(|&md| md == d.day() || (md < 0 && last + 1 + md == d.day()))
    }

    fn weekday_ok(&self, d: Date) -> bool {
        self.by_day.iter().any(|(_, wd)| *wd == d.weekday())
    }
}

/// The dates of a rule, in order.
pub struct Dates<'a> {
    rule: &'a Rule,
    start: Date,
    period: i32,
    /// The rest of the current period, in reverse order.
    buffer: Vec<Date>,
    produced: u32,
    done: bool,
}

impl Iterator for Dates<'_> {
    type Item = Date;

    fn next(&mut self) -> Option<Date> {
        if self.done || self.rule.count.is_some_and(|c| self.produced >= c) {
            return None;
        }
        if self.produced == 0 {
            self.produced = 1;
            return Some(self.start);
        }
        loop {
            if let Some(d) = self.buffer.pop() {
                if d > self.start {
                    self.produced += 1;
                    return Some(d);
                }
                continue;
            }
            if self.period >= MAX_PERIODS {
                self.done = true;
                return None;
            }
            let Some(mut dates) = self.rule.period(self.start, self.period) else {
                self.done = true;
                return None;
            };
            self.period += 1;
            dates.reverse();
            self.buffer = dates;
        }
    }
}

fn until(value: &str) -> Option<Until> {
    let value = value.trim();
    if let Some(utc) = value.strip_suffix(['Z', 'z']) {
        let dt = crate::event::date_time(utc)?;
        return dt
            .to_zoned(jiff::tz::TimeZone::UTC)
            .ok()
            .map(|z| Until::Utc(z.timestamp()));
    }
    if value.len() == 8 {
        return crate::event::date(value).map(Until::Date);
    }
    crate::event::date_time(value).map(Until::Local)
}

fn list<T>(value: &str, item: impl Fn(&str) -> Option<T>) -> Result<Vec<T>, Unsupported> {
    value
        .split(',')
        .map(|v| item(v).ok_or(Unsupported))
        .collect()
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code.trim().to_ascii_uppercase().as_str() {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// The first day of `day`'s week, for weeks that start on `start`.
fn week_start(day: Date, start: Weekday) -> Date {
    let back = day.weekday().since(start);
    day.checked_sub(i64::from(back).days()).unwrap_or(day)
}

/// The dates of the month of `first` that `days` name; a day past the end of
/// the month is skipped, as RFC 5545 asks.
fn month_days(first: Date, days: &[i8]) -> impl Iterator<Item = Date> + '_ {
    let last = first.days_in_month();
    days.iter().filter_map(move |&md| {
        let day = if md > 0 { md } else { last + 1 + md };
        (1..=last)
            .contains(&day)
            .then(|| Date::new(first.year(), first.month(), day).ok())
            .flatten()
    })
}

/// Every `wd` from `from` to `to`, both included.
fn every_weekday(from: Date, to: Date, wd: Weekday) -> impl Iterator<Item = Date> {
    let first = from
        .checked_add(i64::from(wd.since(from.weekday())).days())
        .ok();
    std::iter::successors(first, |d| d.checked_add(1.week()).ok()).take_while(move |d| *d <= to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    /// The first `n` dates of `rule` from `start`.
    fn take(rule: &str, start: &str, n: usize) -> Vec<String> {
        Rule::parse(rule)
            .unwrap()
            .dates(d(start))
            .take(n)
            .map(|d| d.to_string())
            .collect()
    }

    /// Every date up to and including `last`, for rules bound by UNTIL.
    fn upto(rule: &str, start: &str, last: &str) -> Vec<String> {
        let last = d(last);
        Rule::parse(rule)
            .unwrap()
            .dates(d(start))
            .take_while(|x| *x <= last)
            .map(|d| d.to_string())
            .collect()
    }

    fn days(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // The examples of RFC 5545 §3.8.5.3, by their dates.

    #[test]
    fn daily_for_ten() {
        let got = take("FREQ=DAILY;COUNT=10", "1997-09-02", 20);
        assert_eq!(got.len(), 10);
        assert_eq!(got[9], "1997-09-11");
    }

    #[test]
    fn every_ten_days_five_times() {
        assert_eq!(
            take("FREQ=DAILY;INTERVAL=10;COUNT=5", "1997-09-02", 10),
            days(&[
                "1997-09-02",
                "1997-09-12",
                "1997-09-22",
                "1997-10-02",
                "1997-10-12"
            ])
        );
    }

    #[test]
    fn every_day_in_january_yearly_or_daily() {
        let yearly = upto(
            "FREQ=YEARLY;BYMONTH=1;BYDAY=SU,MO,TU,WE,TH,FR,SA",
            "1998-01-01",
            "2000-01-31",
        );
        let daily = upto("FREQ=DAILY;BYMONTH=1", "1998-01-01", "2000-01-31");
        assert_eq!(yearly.len(), 93);
        assert_eq!(yearly, daily);
        assert_eq!(yearly[31], "1999-01-01");
    }

    #[test]
    fn weekly_for_ten() {
        let got = take("FREQ=WEEKLY;COUNT=10", "1997-09-02", 20);
        assert_eq!(got.len(), 10);
        assert_eq!(got[1], "1997-09-09");
        assert_eq!(got[9], "1997-11-04");
    }

    #[test]
    fn every_other_week_on_monday_wednesday_friday() {
        assert_eq!(
            upto(
                "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=MO,WE,FR",
                "1997-09-01",
                "1997-12-23"
            ),
            days(&[
                "1997-09-01",
                "1997-09-03",
                "1997-09-05",
                "1997-09-15",
                "1997-09-17",
                "1997-09-19",
                "1997-09-29",
                "1997-10-01",
                "1997-10-03",
                "1997-10-13",
                "1997-10-15",
                "1997-10-17",
                "1997-10-27",
                "1997-10-29",
                "1997-10-31",
                "1997-11-10",
                "1997-11-12",
                "1997-11-14",
                "1997-11-24",
                "1997-11-26",
                "1997-11-28",
                "1997-12-08",
                "1997-12-10",
                "1997-12-12",
                "1997-12-22",
            ])
        );
    }

    #[test]
    fn tuesday_and_thursday_for_five_weeks() {
        assert_eq!(
            upto(
                "FREQ=WEEKLY;WKST=SU;BYDAY=TU,TH",
                "1997-09-02",
                "1997-10-06"
            ),
            days(&[
                "1997-09-02",
                "1997-09-04",
                "1997-09-09",
                "1997-09-11",
                "1997-09-16",
                "1997-09-18",
                "1997-09-23",
                "1997-09-25",
                "1997-09-30",
                "1997-10-02",
            ])
        );
    }

    #[test]
    fn first_friday_monthly() {
        assert_eq!(
            take("FREQ=MONTHLY;COUNT=10;BYDAY=1FR", "1997-09-05", 20),
            days(&[
                "1997-09-05",
                "1997-10-03",
                "1997-11-07",
                "1997-12-05",
                "1998-01-02",
                "1998-02-06",
                "1998-03-06",
                "1998-04-03",
                "1998-05-01",
                "1998-06-05",
            ])
        );
    }

    #[test]
    fn first_and_last_sunday_every_other_month() {
        assert_eq!(
            take(
                "FREQ=MONTHLY;INTERVAL=2;COUNT=10;BYDAY=1SU,-1SU",
                "1997-09-07",
                20
            ),
            days(&[
                "1997-09-07",
                "1997-09-28",
                "1997-11-02",
                "1997-11-30",
                "1998-01-04",
                "1998-01-25",
                "1998-03-01",
                "1998-03-29",
                "1998-05-03",
                "1998-05-31",
            ])
        );
    }

    #[test]
    fn second_to_last_monday() {
        assert_eq!(
            take("FREQ=MONTHLY;COUNT=6;BYDAY=-2MO", "1997-09-22", 10),
            days(&[
                "1997-09-22",
                "1997-10-20",
                "1997-11-17",
                "1997-12-22",
                "1998-01-19",
                "1998-02-16",
            ])
        );
    }

    #[test]
    fn third_to_last_day() {
        assert_eq!(
            take("FREQ=MONTHLY;BYMONTHDAY=-3", "1997-09-28", 6),
            days(&[
                "1997-09-28",
                "1997-10-29",
                "1997-11-28",
                "1997-12-29",
                "1998-01-29",
                "1998-02-26",
            ])
        );
    }

    #[test]
    fn first_and_last_day() {
        assert_eq!(
            take("FREQ=MONTHLY;COUNT=10;BYMONTHDAY=1,-1", "1997-09-30", 20),
            days(&[
                "1997-09-30",
                "1997-10-01",
                "1997-10-31",
                "1997-11-01",
                "1997-11-30",
                "1997-12-01",
                "1997-12-31",
                "1998-01-01",
                "1998-01-31",
                "1998-02-01",
            ])
        );
    }

    #[test]
    fn every_18_months_on_the_10th_to_15th() {
        assert_eq!(
            take(
                "FREQ=MONTHLY;INTERVAL=18;COUNT=10;BYMONTHDAY=10,11,12,13,14,15",
                "1997-09-10",
                20
            ),
            days(&[
                "1997-09-10",
                "1997-09-11",
                "1997-09-12",
                "1997-09-13",
                "1997-09-14",
                "1997-09-15",
                "1999-03-10",
                "1999-03-11",
                "1999-03-12",
                "1999-03-13",
            ])
        );
    }

    #[test]
    fn every_tuesday_every_other_month() {
        let got = take("FREQ=MONTHLY;INTERVAL=2;BYDAY=TU", "1997-09-02", 14);
        assert_eq!(
            got,
            days(&[
                "1997-09-02",
                "1997-09-09",
                "1997-09-16",
                "1997-09-23",
                "1997-09-30",
                "1997-11-04",
                "1997-11-11",
                "1997-11-18",
                "1997-11-25",
                "1998-01-06",
                "1998-01-13",
                "1998-01-20",
                "1998-01-27",
                "1998-03-03",
            ])
        );
    }

    #[test]
    fn june_and_july_yearly() {
        assert_eq!(
            take("FREQ=YEARLY;COUNT=10;BYMONTH=6,7", "1997-06-10", 20),
            days(&[
                "1997-06-10",
                "1997-07-10",
                "1998-06-10",
                "1998-07-10",
                "1999-06-10",
                "1999-07-10",
                "2000-06-10",
                "2000-07-10",
                "2001-06-10",
                "2001-07-10",
            ])
        );
    }

    #[test]
    fn every_other_year_in_the_first_quarter() {
        assert_eq!(
            take(
                "FREQ=YEARLY;INTERVAL=2;COUNT=10;BYMONTH=1,2,3",
                "1997-03-10",
                20
            ),
            days(&[
                "1997-03-10",
                "1999-01-10",
                "1999-02-10",
                "1999-03-10",
                "2001-01-10",
                "2001-02-10",
                "2001-03-10",
                "2003-01-10",
                "2003-02-10",
                "2003-03-10",
            ])
        );
    }

    #[test]
    fn the_20th_monday_of_the_year() {
        assert_eq!(
            take("FREQ=YEARLY;BYDAY=20MO", "1997-05-19", 3),
            days(&["1997-05-19", "1998-05-18", "1999-05-17"])
        );
    }

    #[test]
    fn every_thursday_in_march() {
        assert_eq!(
            take("FREQ=YEARLY;BYMONTH=3;BYDAY=TH", "1997-03-13", 11),
            days(&[
                "1997-03-13",
                "1997-03-20",
                "1997-03-27",
                "1998-03-05",
                "1998-03-12",
                "1998-03-19",
                "1998-03-26",
                "1999-03-04",
                "1999-03-11",
                "1999-03-18",
                "1999-03-25",
            ])
        );
    }

    #[test]
    fn every_thursday_in_summer() {
        let got = take("FREQ=YEARLY;BYDAY=TH;BYMONTH=6,7,8", "1997-06-05", 14);
        assert_eq!(got[0], "1997-06-05");
        assert_eq!(got[4], "1997-07-03");
        assert_eq!(got[9], "1997-08-07");
        assert_eq!(got[12], "1997-08-28");
        assert_eq!(got[13], "1998-06-04");
    }

    #[test]
    fn friday_the_13th() {
        let got = take("FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13", "1997-09-02", 6);
        assert_eq!(
            got[1..],
            days(&[
                "1998-02-13",
                "1998-03-13",
                "1998-11-13",
                "1999-08-13",
                "2000-10-13"
            ])
        );
    }

    #[test]
    fn the_saturday_after_the_first_sunday() {
        assert_eq!(
            take(
                "FREQ=MONTHLY;BYDAY=SA;BYMONTHDAY=7,8,9,10,11,12,13",
                "1997-09-13",
                10
            ),
            days(&[
                "1997-09-13",
                "1997-10-11",
                "1997-11-08",
                "1997-12-13",
                "1998-01-10",
                "1998-02-07",
                "1998-03-07",
                "1998-04-11",
                "1998-05-09",
                "1998-06-13",
            ])
        );
    }

    #[test]
    fn election_day() {
        assert_eq!(
            take(
                "FREQ=YEARLY;INTERVAL=4;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8",
                "1996-11-05",
                3
            ),
            days(&["1996-11-05", "2000-11-07", "2004-11-02"])
        );
    }

    #[test]
    fn the_third_tuesday_wednesday_or_thursday() {
        assert_eq!(
            take(
                "FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3",
                "1997-09-04",
                10
            ),
            days(&["1997-09-04", "1997-10-07", "1997-11-06"])
        );
    }

    #[test]
    fn the_second_to_last_weekday() {
        assert_eq!(
            take(
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-2",
                "1997-09-29",
                7
            ),
            days(&[
                "1997-09-29",
                "1997-10-30",
                "1997-11-27",
                "1997-12-30",
                "1998-01-29",
                "1998-02-26",
                "1998-03-30",
            ])
        );
    }

    #[test]
    fn the_week_start_changes_every_other_week() {
        assert_eq!(
            take(
                "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO",
                "1997-08-05",
                10
            ),
            days(&["1997-08-05", "1997-08-10", "1997-08-19", "1997-08-24"])
        );
        assert_eq!(
            take(
                "FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU",
                "1997-08-05",
                10
            ),
            days(&["1997-08-05", "1997-08-17", "1997-08-19", "1997-08-31"])
        );
    }

    #[test]
    fn invalid_dates_are_skipped() {
        assert_eq!(
            take("FREQ=MONTHLY;BYMONTHDAY=15,30;COUNT=5", "2007-01-15", 10),
            days(&[
                "2007-01-15",
                "2007-01-30",
                "2007-02-15",
                "2007-03-15",
                "2007-03-30"
            ])
        );
        // The 29th of February comes back only in leap years.
        assert_eq!(
            take("FREQ=YEARLY", "2024-02-29", 3),
            days(&["2024-02-29", "2028-02-29", "2032-02-29"])
        );
        // Monthly on the 31st skips the shorter months.
        assert_eq!(
            take("FREQ=MONTHLY", "2026-01-31", 4),
            days(&["2026-01-31", "2026-03-31", "2026-05-31", "2026-07-31"])
        );
    }

    #[test]
    fn the_first_and_last_weekday_of_a_year_count_that_day() {
        // 2026 starts on a Thursday and ends on a Thursday.
        assert_eq!(
            take("FREQ=YEARLY;BYDAY=1TH", "2026-01-01", 2),
            days(&["2026-01-01", "2027-01-07"])
        );
        assert_eq!(
            take("FREQ=YEARLY;BYDAY=-1TH", "2026-12-31", 2),
            days(&["2026-12-31", "2027-12-30"])
        );
        assert_eq!(
            take("FREQ=YEARLY;BYDAY=1MO", "2026-01-05", 2),
            days(&["2026-01-05", "2027-01-04"])
        );
    }

    #[test]
    fn a_rule_that_never_matches_ends() {
        let rule = Rule::parse("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30").unwrap();
        assert_eq!(rule.dates(date(2026, 1, 1)).count(), 1);
    }

    #[test]
    fn unsupported_rules_are_refused() {
        for rule in [
            "FREQ=HOURLY;INTERVAL=3",
            "FREQ=DAILY;BYHOUR=9,10",
            "FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO",
            "FREQ=YEARLY;BYYEARDAY=1,100",
            "FREQ=DAILY;COUNT=3;UNTIL=20260101",
            "INTERVAL=2",
            "FREQ=DAILY;INTERVAL=0",
            "FREQ=MONTHLY;BYMONTHDAY=32",
            "FREQ=MONTHLY;BYDAY=XX",
            "FREQ=DAILY;RSCALE=HEBREW",
        ] {
            assert_eq!(Rule::parse(rule), Err(Unsupported), "{rule}");
        }
    }

    #[test]
    fn until_takes_three_forms() {
        let rule = Rule::parse("FREQ=DAILY;UNTIL=19971224T000000Z").unwrap();
        assert!(matches!(rule.until, Some(Until::Utc(_))));
        let rule = Rule::parse("FREQ=DAILY;UNTIL=19971224").unwrap();
        assert_eq!(rule.until, Some(Until::Date(date(1997, 12, 24))));
        let rule = Rule::parse("FREQ=DAILY;UNTIL=19971224T090000").unwrap();
        assert_eq!(
            rule.until,
            Some(Until::Local(date(1997, 12, 24).at(9, 0, 0, 0)))
        );
    }
}
