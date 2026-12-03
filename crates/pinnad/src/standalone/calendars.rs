//! Calendars in standalone mode (ADR 0044): the calendars the brain may
//! read, as each snapshot carries them, and what the satellite keeps while
//! pinnad runs: each account's last problem, and the events it added in the
//! last 15 minutes, so the person can remove one again. No event is stored.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::StreamExt;
use pinna_calendar::caldav::{self, Dav, DavError, Discovered, SignIn, Written};
use pinna_calendar::event::{Expanded, Window};
use pinna_calendar::{ics, write};
use pinna_http::ClientKind;
use pinna_http::reqwest::{Client, Url};

/// How long an added event can be removed with `remove_added_event`.
pub const UNDO: Duration = Duration::from_secs(15 * 60);
/// Calendars asked at a time, for memory: each answer is held until its
/// events are taken out.
const AT_ONCE: usize = 3;

/// A calendar the brain may read: on, with what it needs to be asked.
#[derive(Clone, Debug)]
pub struct LiveCalendar {
    pub id: String,
    pub account: String,
    /// The name the brain knows it by.
    pub name: String,
    /// The person whose calendar it is; empty for everyone.
    pub person: String,
    /// A CalDAV calendar the server lets the account write to.
    pub writable: bool,
    pub source: Source,
}

#[derive(Clone)]
pub enum Source {
    CalDav {
        url: Url,
        sign_in: SignIn,
        /// The account's own addresses, to know its invitations.
        addresses: Arc<[String]>,
    },
    Subscription {
        url: Url,
    },
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The addresses can carry a token, and the sign-in is a secret.
        f.write_str(match self {
            Source::CalDav { .. } => "CalDav",
            Source::Subscription { .. } => "Subscription",
        })
    }
}

/// An event this satellite added, which `remove_added_event` can remove.
#[derive(Clone, Debug)]
pub struct Added {
    pub calendar: String,
    pub calendar_name: String,
    pub title: String,
    /// The event as the result read it back, which also tells the same
    /// event twice apart: `Dentist, Thursday 4 December 2026, 15:00 to
    /// 16:00`.
    pub said: String,
    pub written: Written,
    pub at: Instant,
}

/// What the calendars share while pinnad runs.
pub struct Desk {
    pub client: Client,
    /// Each account's last problem, as one sentence.
    problems: Mutex<BTreeMap<String, String>>,
    added: Mutex<Vec<Added>>,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            client: pinna_http::client(ClientKind::Mcp),
            problems: Mutex::default(),
            added: Mutex::default(),
        }
    }
}

impl Desk {
    pub fn problem(&self, account: &str) -> Option<String> {
        self.problems
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned()
    }

    fn set_problem(&self, account: &str, problem: Option<String>) {
        let mut problems = self.problems.lock().unwrap_or_else(PoisonError::into_inner);
        match problem {
            Some(problem) => problems.insert(account.to_owned(), problem),
            None => problems.remove(account),
        };
    }

    /// The events added since `now - UNDO`, oldest first.
    pub fn added(&self, now: Instant) -> Vec<Added> {
        let mut added = self.added.lock().unwrap_or_else(PoisonError::into_inner);
        added.retain(|a| now.saturating_duration_since(a.at) < UNDO);
        added.clone()
    }

    pub fn push_added(&self, event: Added) {
        self.added
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }

    pub fn forget_added(&self, written: &Written) {
        self.added
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|a| a.written != *written);
    }

    /// An account was removed: so are its problem and what it added.
    pub fn forget_account(&self, account: &str, calendars: &[String]) {
        self.set_problem(account, None);
        self.added
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|a| !calendars.contains(&a.calendar));
    }
}

/// The calendars as a snapshot carries them.
#[derive(Clone)]
pub struct Calendars {
    /// The calendars that are on and have what they need.
    pub list: Arc<Vec<LiveCalendar>>,
    pub desk: Arc<Desk>,
}

impl Calendars {
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            list: Arc::default(),
            desk: Arc::default(),
        }
    }
}

/// What an account's address led to.
pub enum Lookup {
    CalDav(Discovered),
    /// A subscription's file, by its own name or its host.
    Subscription {
        name: String,
    },
}

/// Finds a CalDAV account's calendars, or reads a subscription's file and
/// its name. The error is one sentence for the owner.
pub async fn look_up(
    client: &Client,
    url: &Url,
    sign_in: Option<&SignIn>,
) -> Result<Lookup, String> {
    match sign_in {
        Some(sign_in) => Dav { client, sign_in }
            .discover(url)
            .await
            .map(Lookup::CalDav)
            .map_err(|e| owner_sentence(&e)),
        None => {
            let text = caldav::fetch(client, url)
                .await
                .map_err(|e| owner_sentence(&e))?;
            let calendars = ics::parse(&text).map_err(|_| NOT_ICALENDAR.to_owned())?;
            if !calendars.iter().any(|c| c.name == "VCALENDAR") {
                return Err(NOT_ICALENDAR.into());
            }
            let name = write::calendar_name(&calendars)
                .or_else(|| url.host_str().map(str::to_owned))
                .unwrap_or_else(|| "Subscription".into());
            Ok(Lookup::Subscription {
                name: name
                    .chars()
                    .take(pinna_assist::config::CALENDAR_NAME_MAX)
                    .collect(),
            })
        }
    }
}

const NOT_ICALENDAR: &str = "The address doesn't hold a calendar in iCalendar format. Copy the \
calendar's address in iCal format.";

/// Why an account couldn't be read, for the owner, with what to do.
pub fn owner_sentence(e: &DavError) -> String {
    match e {
        DavError::SignIn => "The server refused the user name or password. iCloud and Fastmail \
need an app password, not the account's own password."
            .into(),
        DavError::NoCalendars => "No calendars were found at this address. Enter the server's \
address, such as https://caldav.icloud.com."
            .into(),
        DavError::Unreachable => "The server couldn't be reached. Check the address.".into(),
        DavError::NotFound => "Nothing was found at this address. Check it.".into(),
        DavError::TooLarge => "The answer is larger than the satellite reads: 2 MB from a CalDAV \
server, 4 MB for a subscription."
            .into(),
        DavError::Malformed => "The server's answer couldn't be read. Check that the address is a \
CalDAV server or a calendar in iCalendar format."
            .into(),
        other => capital(&format!("{other}.")),
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What reading the calendars found.
pub struct Reading {
    /// The occurrences, each with the index of its calendar as `source`.
    pub expanded: Expanded,
    /// The calendars that couldn't be read, by index, with why.
    pub failed: Vec<(usize, String)>,
}

/// Asks each calendar for the events in `window`, a few at a time, until
/// `deadline`. A calendar that hasn't answered by then is named as too
/// slow.
pub async fn read(
    desk: &Arc<Desk>,
    calendars: &[&LiveCalendar],
    window: &Window,
    deadline: Instant,
) -> Reading {
    // A day more on each side: the server reads times without a zone in its
    // own, and the expansion cuts the window exactly.
    let edge = |day: jiff::civil::Date, days: i64| {
        day.checked_add(jiff::ToSpan::days(days))
            .unwrap_or(day)
            .strftime("%Y%m%dT000000Z")
            .to_string()
    };
    let (start, end) = (edge(window.from, -1), edge(window.to, 1));
    // Each request owns what it needs, so the stream holds no borrows.
    let jobs: Vec<(usize, LiveCalendar)> =
        calendars.iter().map(|c| (*c).clone()).enumerate().collect();
    let mut answers = futures::stream::iter(jobs)
        .map(|(i, calendar)| {
            let (desk, start, end) = (desk.clone(), start.clone(), end.clone());
            async move { (i, ask(&desk, &calendar, &start, &end).await) }
        })
        .buffer_unordered(AT_ONCE);
    let mut reading = Reading {
        expanded: Expanded::default(),
        failed: Vec::new(),
    };
    let mut done = vec![false; calendars.len()];
    // An account's problem: what the first of its calendars to fail met.
    let mut problems: BTreeMap<&str, String> = BTreeMap::new();
    let deadline = tokio::time::Instant::from_std(deadline);
    while let Ok(Some((i, answer))) = tokio::time::timeout_at(deadline, answers.next()).await {
        done[i] = true;
        let calendar = calendars[i];
        match answer {
            Ok(texts) => {
                let own: &[String] = match &calendar.source {
                    Source::CalDav { addresses, .. } => addresses,
                    Source::Subscription { .. } => &[],
                };
                reading.expanded.source = i;
                let mut unreadable = 0;
                for text in texts {
                    match ics::parse(&text) {
                        Ok(parsed) => pinna_calendar::event::expand(
                            &parsed,
                            window,
                            own,
                            &mut reading.expanded,
                        ),
                        Err(_) => unreadable += 1,
                    }
                }
                if unreadable > 0 {
                    tracing::warn!(
                        "calendar {}: {unreadable} calendar objects couldn't be read",
                        calendar.id
                    );
                }
            }
            Err(e) => {
                tracing::warn!("calendar {}: {e}", calendar.id);
                problems
                    .entry(&calendar.account)
                    .or_insert_with(|| owner_sentence(&e));
                reading.failed.push((i, e.to_string()));
            }
        }
    }
    for (i, _) in done.iter().enumerate().filter(|(_, done)| !**done) {
        tracing::warn!("calendar {}: no answer in time", calendars[i].id);
        problems
            .entry(&calendars[i].account)
            .or_insert_with(|| owner_sentence(&DavError::Timeout));
        reading.failed.push((i, "it didn't answer in time".into()));
    }
    // An account read without a problem this time has none.
    for calendar in calendars {
        let problem = problems.get(calendar.account.as_str()).cloned();
        desk.set_problem(&calendar.account, problem);
    }
    reading.failed.sort_by_key(|(i, _)| *i);
    reading
}

async fn ask(
    desk: &Desk,
    calendar: &LiveCalendar,
    start: &str,
    end: &str,
) -> Result<Vec<String>, DavError> {
    match &calendar.source {
        Source::CalDav { url, sign_in, .. } => {
            Dav {
                client: &desk.client,
                sign_in,
            }
            .events(url, start, end)
            .await
        }
        Source::Subscription { url } => caldav::fetch(&desk.client, url)
            .await
            .map(|text| vec![text]),
    }
}

#[cfg(test)]
pub mod fake;
