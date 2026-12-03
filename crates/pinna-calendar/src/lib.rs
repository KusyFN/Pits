//! Calendars for standalone mode (ADR 0044): iCalendar read and written,
//! repeating events expanded on the satellite, and a small CalDAV client.

pub mod caldav;
pub mod event;
pub mod ics;
pub mod rrule;
pub mod write;
pub mod zone;

/// Why a calendar couldn't be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the calendar data is malformed: {0}")]
    Malformed(&'static str),
}
