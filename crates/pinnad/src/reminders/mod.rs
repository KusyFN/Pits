#![allow(dead_code)] // Until the tools, the Brain and the API use it (ADR 0047).
//! Reminders and alarms that ring on the satellite (ADR 0047): what each one
//! is, the durable `reminders.toml` beside `notes.toml` with its recordings
//! beside it, and the rules for when each comes due. The tools and the voice
//! flow call [`Reminders`]; this module plays and rings nothing itself.

mod schedule;
#[cfg(test)]
mod tests;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::civil::{DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serde::{Deserialize, Serialize};

use crate::people::People;
use crate::people::notes::{EVERYONE, Source};
use crate::standalone::service::Refusal;
use crate::store::{Store, write_durable};

pub const MAX_REMINDERS: usize = 30;
pub const MAX_TEXT: usize = 200;
/// With [`MAX_REMINDERS`], this keeps all the recordings under 6 MB.
pub const MAX_AUDIO: usize = 200 * 1024;
pub const MAX_AHEAD_DAYS: i64 = 366;
/// A reminder with words rings this late after it came due, and no later.
pub const LATE_REMINDER: Duration = Duration::from_secs(5 * 60);
/// An alarm rings this late after it came due, and no later.
pub const LATE_ALARM: Duration = Duration::from_secs(60 * 60);
/// A missed reminder or alarm is kept this long after it came due.
pub const MISSED_KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// The same mode as the notes file, which holds what people said.
const FILE_MODE: u32 = 0o600;

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Once,
    Daily,
    Weekdays,
    Weekends,
    /// Bit 0 is Monday, bit 6 is Sunday. Never 0.
    Days(u8),
}

impl Repeat {
    /// "once"/"none"/"" → Once; "daily"; "weekdays" (Mon–Fri); "weekends"; or
    /// day names separated by commas and/or spaces, case-insensitive, short or
    /// full ("mon", "Monday"). Unknown words or no days → Err(sentence).
    pub fn parse(text: &str) -> Result<Repeat, String> {
        let text = text.trim().to_lowercase();
        match text.as_str() {
            "" | "once" | "none" => return Ok(Repeat::Once),
            "daily" => return Ok(Repeat::Daily),
            "weekdays" => return Ok(Repeat::Weekdays),
            "weekends" => return Ok(Repeat::Weekends),
            _ => {}
        }
        let mut days = 0u8;
        for word in text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|w| !w.is_empty())
        {
            let index = DAYS.iter().position(|day| {
                let day = day.to_lowercase();
                word == day || word == &day[..3]
            });
            let Some(index) = index else {
                return Err(format!(
                    "There is no day called {word}. Say days such as Monday and Friday, or daily, weekdays or weekends."
                ));
            };
            days |= 1 << index;
        }
        if days == 0 {
            return Err("Say the days, such as Monday and Friday.".into());
        }
        Ok(Repeat::Days(days))
    }

    /// The stored form: "once", "daily", "weekdays", "weekends", or the short
    /// day names in week order, as "mon,wed,fri".
    pub fn as_str(&self) -> String {
        match self {
            Repeat::Once => "once".into(),
            Repeat::Daily => "daily".into(),
            Repeat::Weekdays => "weekdays".into(),
            Repeat::Weekends => "weekends".into(),
            Repeat::Days(bits) => (0..7)
                .filter(|i| bits & (1 << i) != 0)
                .map(|i| &DAYS[i][..3])
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
                .join(","),
        }
    }

    /// The words that read back a repeat: "every day", "on weekdays", and so on.
    /// Empty for a one-off.
    pub fn label(&self) -> String {
        match self {
            Repeat::Once => String::new(),
            Repeat::Daily => "every day".into(),
            Repeat::Weekdays => "on weekdays".into(),
            Repeat::Weekends => "on weekends".into(),
            Repeat::Days(bits) => {
                let names: Vec<&str> = (0..7)
                    .filter(|i| bits & (1 << i) != 0)
                    .map(|i| DAYS[i])
                    .collect();
                let list = match names.split_last() {
                    Some((last, [])) => last.to_string(),
                    Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
                    None => String::new(),
                };
                format!("every {list}")
            }
        }
    }

    /// Whether the repeat falls on `day`. A one-off falls on whichever day it
    /// is set for, so it includes every day.
    pub fn includes(&self, day: Weekday) -> bool {
        let offset = day.to_monday_zero_offset() as u32;
        match self {
            Repeat::Once | Repeat::Daily => true,
            Repeat::Weekdays => offset < 5,
            Repeat::Weekends => offset >= 5,
            Repeat::Days(bits) => bits & (1 << offset) != 0,
        }
    }
}

/// One reminder, or an alarm when `text` is absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    /// Assigned by pinnad (`r1`, `r2`, ...) and never reused.
    pub id: String,
    /// [`EVERYONE`], or the id of the person the reminder is for.
    pub list: String,
    /// The local time of the next time it comes due, to the minute.
    #[serde(with = "civil_minute")]
    pub at: DateTime,
    #[serde(with = "repeat_text")]
    pub repeat: Repeat,
    /// The words to speak. Absent for an alarm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The recording's file name in the reminders directory. Present with
    /// `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    pub source: Source,
    pub saved_unix_ms: u64,
    /// Goes up with every edit; an edit names the revision it was made on.
    pub revision: u64,
    /// When the reminder came due and nobody stopped it: the due instant of
    /// `at`. Absent unless missed and not yet spoken or expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed_unix_ms: Option<u64>,
}

impl Reminder {
    pub fn is_alarm(&self) -> bool {
        self.text.is_none()
    }
}

/// A reminder to set, or the new version of one to change.
pub struct NewReminder {
    pub list: String,
    pub at: DateTime,
    pub repeat: Repeat,
    /// Trimmed by the store; `Some("")` is refused.
    pub text: Option<String>,
    /// Required when `text` is `Some`.
    pub audio: Option<Vec<u8>>,
    pub source: Source,
}

/// Why the store refused. The callers refuse a missing time zone
/// themselves, before they record any words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    BadTime,
    TooLong,
    Full,
    NotRecorded,
    Unknown,
    NoList,
    Changed,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::BadTime => "bad_time",
            Reason::TooLong => "too_long",
            Reason::Full => "full",
            Reason::NotRecorded => "not_recorded",
            Reason::Unknown => "unknown_reminder",
            Reason::NoList => "no_list",
            Reason::Changed => "changed",
        }
    }
}

/// A reminder that was not set or changed, with the sentence to tell the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub reason: Reason,
    pub sentence: String,
}

impl Refused {
    pub fn refusal(&self) -> Refusal {
        match self.reason {
            Reason::Unknown | Reason::NoList => Refusal::NotFound(self.sentence.clone()),
            Reason::Changed => Refusal::Conflict(self.sentence.clone()),
            _ => Refusal::Invalid(self.sentence.clone()),
        }
    }
}

fn refuse(reason: Reason, sentence: impl Into<String>) -> Refused {
    Refused {
        reason,
        sentence: sentence.into(),
    }
}

fn unknown(id: &str) -> Refused {
    refuse(
        Reason::Unknown,
        format!("There is no reminder {id}. list_reminders lists them."),
    )
}

fn unsaved(e: io::Error) -> Refused {
    refuse(
        Reason::NotRecorded,
        format!(
            "Pinna couldn't save the reminders: {e}. Check the satellite's storage and try again."
        ),
    )
}

/// What [`Reminders::tend`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tended {
    /// Ids to ring now, in due order; at the same instant alarms come before
    /// reminders.
    pub ring: Vec<String>,
    /// Became missed now: came due before watching, and too late to ring.
    pub missed: Vec<String>,
    /// Removed, or advanced without ringing, more than [`MISSED_KEEP`] late.
    pub dropped: Vec<String>,
    /// Missed ones older than [`MISSED_KEEP`]: one-offs removed, repeating
    /// ones' missed state cleared.
    pub expired: Vec<String>,
}

/// What `reminders.toml` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct RemindersFile {
    /// The number the next id takes; it only grows, so an id isn't reused
    /// after its reminder was removed.
    next_id: u64,
    #[serde(rename = "reminder")]
    reminders: Vec<Reminder>,
}

impl RemindersFile {
    fn take_id(&mut self) -> String {
        // The file starts at r1: a new file has next_id 0.
        self.next_id = self.next_id.max(1);
        let id = format!("r{}", self.next_id);
        self.next_id += 1;
        id
    }
}

struct Inner {
    store: Store<RemindersFile>,
    file: RemindersFile,
}

pub struct Reminders {
    inner: Mutex<Inner>,
    dir: PathBuf,
    people: Arc<People>,
}

impl Reminders {
    /// Read the file. A load failure logs a warning and starts empty.
    pub fn open(file: &Path, dir: &Path, people: Arc<People>) -> Self {
        let (store, saved, _) = Store::load(file, FILE_MODE, RemindersFile::default());
        Self {
            inner: Mutex::new(Inner { store, file: saved }),
            dir: dir.to_owned(),
            people,
        }
    }

    /// Live reminders only (see [`Self::is_live`]), sorted by `at`, then id.
    /// Reads no file.
    pub fn all(&self) -> Vec<Reminder> {
        let inner = self.inner();
        let mut out = self.live(&inner.file);
        out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// What a request sees: everyone's and, with a person, theirs.
    pub fn visible(&self, person: Option<&str>) -> Vec<Reminder> {
        self.all()
            .into_iter()
            .filter(|r| r.list == EVERYONE || Some(r.list.as_str()) == person)
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Reminder> {
        let inner = self.inner();
        self.position(&inner.file, id)
            .map(|index| inner.file.reminders[index].clone())
    }

    /// Sets a reminder. `now` is the current moment in the satellite's zone.
    pub fn add(&self, new: NewReminder, now: &Zoned) -> Result<Reminder, Refused> {
        let mut inner = self.inner();
        let (text, at) = self.check(&new, now, &inner.file, None)?;
        let mut next = inner.file.clone();
        let id = next.take_id();
        let audio = self.record(&id, text.is_some(), new.audio.as_deref())?;
        let reminder = Reminder {
            id,
            list: new.list,
            at,
            repeat: new.repeat,
            text,
            audio,
            source: new.source,
            saved_unix_ms: unix_ms(now.timestamp()),
            revision: 1,
            missed_unix_ms: None,
        };
        next.reminders.push(reminder.clone());
        if let Err(e) = self.commit(&mut inner, next, &[]) {
            self.remove_recording(&reminder);
            return Err(unsaved(e));
        }
        Ok(reminder)
    }

    /// Dashboard edit: `revision` must match the reminder's (Changed
    /// otherwise), and Unknown if it is gone. Clears its missed state and
    /// replaces its recording.
    pub fn edit(
        &self,
        id: &str,
        revision: u64,
        new: NewReminder,
        now: &Zoned,
    ) -> Result<Reminder, Refused> {
        let mut inner = self.inner();
        let index = self.position(&inner.file, id).ok_or_else(|| unknown(id))?;
        let old = inner.file.reminders[index].clone();
        if old.revision != revision {
            return Err(refuse(
                Reason::Changed,
                format!(
                    "Someone changed reminder {id} since you opened it. Reload to see the change."
                ),
            ));
        }
        let (text, at) = self.check(&new, now, &inner.file, Some(id))?;
        let audio = self.record(id, text.is_some(), new.audio.as_deref())?;
        let reminder = Reminder {
            id: old.id.clone(),
            list: new.list,
            at,
            repeat: new.repeat,
            text,
            audio,
            source: new.source,
            saved_unix_ms: unix_ms(now.timestamp()),
            revision: old.revision + 1,
            missed_unix_ms: None,
        };
        let mut next = inner.file.clone();
        next.reminders[index] = reminder.clone();
        // A recording with the same name was just replaced; only one that
        // the reminder no longer has is removed.
        let gone: Vec<Reminder> = if reminder.audio.is_none() {
            vec![old]
        } else {
            vec![]
        };
        if let Err(e) = self.commit(&mut inner, next, &gone) {
            return Err(unsaved(e));
        }
        Ok(reminder)
    }

    /// Removes it and its recording. A missing id is `Ok(None)`.
    pub fn delete(&self, id: &str) -> Result<Option<Reminder>, Refused> {
        let mut inner = self.inner();
        let Some(index) = self.position(&inner.file, id) else {
            return Ok(None);
        };
        let removed = inner.file.reminders[index].clone();
        let mut next = inner.file.clone();
        next.reminders.remove(index);
        self.commit(&mut inner, next, std::slice::from_ref(&removed))
            .map_err(unsaved)?;
        Ok(Some(removed))
    }

    /// Removes one that the request sees; otherwise Unknown.
    pub fn cancel_visible(&self, id: &str, person: Option<&str>) -> Result<Reminder, Refused> {
        let found = self
            .visible(person)
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| unknown(id))?;
        self.delete(id)?;
        Ok(found)
    }

    /// The recording's path, if the reminder has one and the file exists.
    pub fn audio_path(&self, id: &str) -> Option<PathBuf> {
        let inner = self.inner();
        let index = self.position(&inner.file, id)?;
        let path = self.dir.join(inner.file.reminders[index].audio.as_ref()?);
        path.exists().then_some(path)
    }

    /// Classifies what is due at `now` (ADR 0047), saves what changed, and
    /// returns it. `watched_since` is when the satellite started watching
    /// the clock: what came due after it rings, and what came due before it
    /// rings only while it is still recent.
    pub fn tend(&self, now: Timestamp, tz: &TimeZone, watched_since: Timestamp) -> Tended {
        let mut inner = self.inner();
        let mut next = inner.file.clone();
        let mut tended = Tended::default();
        // Due instant, alarm, id: for the order of the ring.
        let mut ringing: Vec<(Timestamp, bool, String)> = vec![];
        let mut removing: Vec<String> = vec![];

        for r in next.reminders.iter_mut().filter(|r| self.is_live(&r.list)) {
            let one_off = r.repeat == Repeat::Once;
            if one_off && r.missed_unix_ms.is_some() {
                continue;
            }
            // A repeat far behind counts only its latest time due; the earlier
            // ones are dropped silently.
            if !one_off
                && schedule::due(r.at, tz) <= now
                && let Some(latest) = schedule::latest_at_or_before(r.at, r.repeat, now, tz)
            {
                r.at = r.at.max(latest);
            }
            let instant = schedule::due(r.at, tz);
            if instant > now {
                continue;
            }
            let alarm = r.is_alarm();
            let id = r.id.clone();
            if instant >= watched_since {
                ringing.push((instant, alarm, id));
                continue;
            }
            let late = now.as_nanosecond() - instant.as_nanosecond();
            let ring_within = if alarm { LATE_ALARM } else { LATE_REMINDER };
            if late < ring_within.as_nanos() as i128 {
                ringing.push((instant, alarm, id));
            } else if late < MISSED_KEEP.as_nanos() as i128 {
                r.missed_unix_ms = Some(unix_ms(instant));
                if !one_off {
                    r.at = schedule::after(r.at, now, tz, r.repeat);
                }
                tracing::info!("reminder {id} missed");
                tended.missed.push(id);
            } else {
                if one_off {
                    removing.push(id.clone());
                } else {
                    r.at = schedule::after(r.at, now, tz, r.repeat);
                }
                tracing::info!("reminder {id} dropped, too late to ring");
                tended.dropped.push(id);
            }
        }

        let cutoff = unix_ms(now).saturating_sub(MISSED_KEEP.as_millis() as u64);
        for r in next.reminders.iter_mut().filter(|r| self.is_live(&r.list)) {
            if r.missed_unix_ms.is_none_or(|missed| missed >= cutoff) {
                continue;
            }
            tracing::info!("reminder {} missed for good", r.id);
            if r.repeat == Repeat::Once {
                removing.push(r.id.clone());
            } else {
                r.missed_unix_ms = None;
            }
            tended.expired.push(r.id.clone());
        }

        let (gone, kept): (Vec<Reminder>, Vec<Reminder>) = next
            .reminders
            .into_iter()
            .partition(|r| removing.contains(&r.id));
        next.reminders = kept;

        ringing.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        tended.ring = ringing.into_iter().map(|(_, _, id)| id).collect();

        if next != inner.file
            && let Err(e) = self.commit(&mut inner, next, &gone)
        {
            tracing::warn!("saving reminders: {e}");
        }
        tended
    }

    /// The ring for the reminder's current `at` has ended (ADR 0047). Heard:
    /// a one-off is removed, and a repeat moves to its next time. Not heard:
    /// it is missed, a one-off keeps its `at`, and a repeat moves on. Unknown
    /// ids are ignored.
    pub fn rang(&self, id: &str, heard: bool, now: Timestamp, tz: &TimeZone) {
        let mut inner = self.inner();
        let Some(index) = self.position(&inner.file, id) else {
            return;
        };
        let mut next = inner.file.clone();
        let mut gone = vec![];
        let due_at = schedule::due(next.reminders[index].at, tz);
        let r = &mut next.reminders[index];
        if !heard {
            r.missed_unix_ms = Some(unix_ms(due_at));
        }
        if r.repeat == Repeat::Once {
            if heard {
                gone.push(next.reminders.remove(index));
            }
        } else {
            r.at = schedule::after(r.at, now, tz, r.repeat);
        }
        if let Err(e) = self.commit(&mut inner, next, &gone) {
            tracing::warn!("saving reminders: {e}");
        }
    }

    /// Missed reminders with words to speak: with `person`, that person's
    /// and everyone's; with None, all of them (the Action button). Oldest
    /// missed first.
    pub fn missed_to_speak(&self, person: Option<&str>) -> Vec<Reminder> {
        self.missed_where(|r| {
            r.text.is_some()
                && (person.is_none() || r.list == EVERYONE || Some(r.list.as_str()) == person)
        })
    }

    /// Missed reminders with words for everyone, oldest first. Spoken after a
    /// request of someone who isn't on the list.
    pub fn missed_for_everyone(&self) -> Vec<Reminder> {
        self.missed_where(|r| r.text.is_some() && r.list == EVERYONE)
    }

    /// A missed reminder was spoken: a one-off is removed, and a repeating
    /// one's missed state is cleared. Only a missed one is changed.
    pub fn spoken(&self, id: &str) {
        let mut inner = self.inner();
        let Some(index) = self.position(&inner.file, id) else {
            return;
        };
        if inner.file.reminders[index].missed_unix_ms.is_none() {
            return;
        }
        let mut next = inner.file.clone();
        let mut gone = vec![];
        if next.reminders[index].repeat == Repeat::Once {
            gone.push(next.reminders.remove(index));
        } else {
            next.reminders[index].missed_unix_ms = None;
        }
        if let Err(e) = self.commit(&mut inner, next, &gone) {
            tracing::warn!("saving reminders: {e}");
        }
    }

    /// Missed reminders with words, for the ring and the status.
    pub fn missed_count(&self) -> usize {
        self.missed_where(|r| r.text.is_some()).len()
    }

    /// The next live reminder or alarm still to come due after `now`, with
    /// its instant. A missed one-off doesn't count.
    pub fn next_due(&self, now: Timestamp, tz: &TimeZone) -> Option<(Timestamp, Reminder)> {
        let inner = self.inner();
        self.live(&inner.file)
            .into_iter()
            .filter(|r| !(r.repeat == Repeat::Once && r.missed_unix_ms.is_some()))
            .map(|r| (schedule::due(r.at, tz), r))
            .filter(|(instant, _)| *instant > now)
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a reminder's list is `everyone` or a person People knows now.
    /// A reminder whose list is neither is invisible and pruned on the next
    /// save; a removed person's reminders are removed with them.
    fn is_live(&self, list: &str) -> bool {
        list == EVERYONE || self.people.person_now(list).is_some()
    }

    fn live(&self, file: &RemindersFile) -> Vec<Reminder> {
        file.reminders
            .iter()
            .filter(|r| self.is_live(&r.list))
            .cloned()
            .collect()
    }

    fn position(&self, file: &RemindersFile, id: &str) -> Option<usize> {
        file.reminders
            .iter()
            .position(|r| r.id == id && self.is_live(&r.list))
    }

    fn missed_where(&self, keep: impl Fn(&Reminder) -> bool) -> Vec<Reminder> {
        let inner = self.inner();
        let mut out: Vec<Reminder> = self
            .live(&inner.file)
            .into_iter()
            .filter(|r| r.missed_unix_ms.is_some() && keep(r))
            .collect();
        out.sort_by(|a, b| {
            a.missed_unix_ms
                .cmp(&b.missed_unix_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    /// Checks what a reminder says and when: the list, the words, the
    /// recording's size, the room left, and the time. `editing` is the id of
    /// the reminder being changed, which doesn't take up room of its own.
    /// Returns the trimmed words and the time to keep.
    fn check(
        &self,
        new: &NewReminder,
        now: &Zoned,
        file: &RemindersFile,
        editing: Option<&str>,
    ) -> Result<(Option<String>, DateTime), Refused> {
        if !self.is_live(&new.list) {
            return Err(refuse(
                Reason::NoList,
                "There is no such list. Choose everyone or a person on the list.",
            ));
        }
        let text = match &new.text {
            Some(text) => {
                let text = text.trim();
                if text.is_empty() || text.chars().count() > MAX_TEXT {
                    return Err(refuse(
                        Reason::TooLong,
                        "A reminder's words have 1 to 200 characters.",
                    ));
                }
                Some(text.to_owned())
            }
            None => None,
        };
        if text.is_some() {
            let audio = new.audio.as_deref().ok_or_else(|| {
                refuse(
                    Reason::NotRecorded,
                    "The voice service couldn't record the words. Try again.",
                )
            })?;
            if audio.len() > MAX_AUDIO {
                return Err(refuse(
                    Reason::Full,
                    "A reminder's recording can be at most 200 kB. Shorten the words.",
                ));
            }
        }
        let live = file
            .reminders
            .iter()
            .filter(|r| self.is_live(&r.list))
            .count();
        if editing.is_none() && live >= MAX_REMINDERS {
            return Err(refuse(
                Reason::Full,
                "The satellite holds 30 reminders and alarms. Cancel one first.",
            ));
        }

        let tz = now.time_zone();
        let now_ts = now.timestamp();
        // Minute precision: the seconds are dropped.
        let at = new.at.date().at(new.at.hour(), new.at.minute(), 0, 0);
        let at = schedule::first(at, now_ts, tz, new.repeat);
        let instant = schedule::due(at, tz);
        if new.repeat == Repeat::Once && instant <= now_ts {
            return Err(refuse(Reason::BadTime, "That time has passed."));
        }
        if instant.as_second() - now_ts.as_second() > MAX_AHEAD_DAYS * 24 * 60 * 60 {
            return Err(refuse(
                Reason::BadTime,
                format!("A reminder can be at most {MAX_AHEAD_DAYS} days ahead."),
            ));
        }
        Ok((text, at))
    }

    /// Writes the recording for words, durably, before the file names it.
    fn record(
        &self,
        id: &str,
        words: bool,
        audio: Option<&[u8]>,
    ) -> Result<Option<String>, Refused> {
        let (true, Some(audio)) = (words, audio) else {
            return Ok(None);
        };
        let name = format!("{id}.mp3");
        write_durable(&self.dir.join(&name), audio, FILE_MODE).map_err(|e| {
            refuse(
                Reason::NotRecorded,
                format!("Pinna couldn't save the recording: {e}. Check the satellite's storage and try again."),
            )
        })?;
        Ok(Some(name))
    }

    /// Saves `next` and removes the recordings of what it no longer holds:
    /// `gone`, and the reminders of people who were removed. Nothing changes
    /// in memory when the save fails.
    fn commit(
        &self,
        inner: &mut Inner,
        mut next: RemindersFile,
        gone: &[Reminder],
    ) -> io::Result<()> {
        let (live, dead): (Vec<Reminder>, Vec<Reminder>) = next
            .reminders
            .into_iter()
            .partition(|r| self.is_live(&r.list));
        next.reminders = live;
        inner.store.try_save(&next)?;
        inner.file = next;
        for r in gone.iter().chain(&dead) {
            self.remove_recording(r);
        }
        Ok(())
    }

    fn remove_recording(&self, r: &Reminder) {
        let Some(name) = &r.audio else {
            return;
        };
        if let Err(e) = fs::remove_file(self.dir.join(name))
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("removing the recording of reminder {}: {e}", r.id);
        }
    }
}

/// The read-back line for the brain: "Reminder r3 for Anna, Saturday 5 December
/// at 18:00: call the plumber." / "Alarm r4 for everyone, on weekdays at
/// 07:00, next Monday 8 December." `whose` is "everyone" or the person's name.
pub fn describe(r: &Reminder, whose: &str) -> String {
    let kind = if r.is_alarm() { "Alarm" } else { "Reminder" };
    let when = match r.repeat {
        Repeat::Once => r.at.strftime("%A %-d %B at %H:%M").to_string(),
        repeat => format!(
            "{} at {}, next {}",
            repeat.label(),
            r.at.strftime("%H:%M"),
            r.at.strftime("%A %-d %B")
        ),
    };
    let tail = match &r.text {
        Some(text) => format!(": {text}."),
        None => ".".into(),
    };
    format!("{kind} {} for {whose}, {when}{tail}", r.id)
}

fn unix_ms(t: Timestamp) -> u64 {
    u64::try_from(t.as_millisecond()).unwrap_or(0)
}

/// The local time as the file keeps it: `2026-12-05T18:00`.
mod civil_minute {
    use jiff::civil::DateTime;
    use serde::{Deserialize, Deserializer, Serializer};

    const FORMAT: &str = "%Y-%m-%dT%H:%M";

    pub fn serialize<S: Serializer>(at: &DateTime, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&at.strftime(FORMAT))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime, D::Error> {
        let text = String::deserialize(d)?;
        DateTime::strptime(FORMAT, &text).map_err(serde::de::Error::custom)
    }
}

/// The repeat as the file keeps it: "daily", "mon,wed,fri", and so on.
mod repeat_text {
    use super::Repeat;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(repeat: &Repeat, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&repeat.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Repeat, D::Error> {
        let text = String::deserialize(d)?;
        Repeat::parse(&text).map_err(serde::de::Error::custom)
    }
}
