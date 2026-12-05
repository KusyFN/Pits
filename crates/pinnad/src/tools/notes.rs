//! The note tools (ADR 0042): `save_note` and `forget_note`. They keep and
//! remove the notes of the person a request runs as, and the notes for
//! everyone. The brain may use them only on what the person said: a note's
//! words must be words of the request's text, and they refuse once the brain
//! has seen another tool's result, since such text can be anyone's.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Args, DeviceTools, reminders};
use crate::people::People;
use crate::people::notes::{EVERYONE, MAX_NOTE, MAX_NOTES, NoteEdit, Source, Switches};
use crate::standalone::AssistLive;

pub const SAVE: &str = "save_note";
pub const FORGET: &str = "forget_note";

const ORDER: &str = "Notes change only on what the person says, before other tools answer. Ask them to say it again.";
const WORDS: &str =
    "A note uses only words the person said in this request. Save their words as they said them.";
const TOO_LONG: &str = "A note has at most 200 characters. Save a shorter one.";
const UNAVAILABLE: &str = "Notes aren't available on this satellite.";

pub fn is_note_tool(name: &str) -> bool {
    name == SAVE || name == FORGET
}

/// The switches of the note tools as the owner set them; both are on by
/// default.
pub fn switches(live: &AssistLive) -> Switches {
    let on = |name: &str| live.switches.get(name).copied().unwrap_or(true);
    Switches {
        save: on(SAVE),
        forget: on(FORGET),
    }
}

/// What one standalone run's note tools know: the person the request runs
/// as, the words the person said, and whether the brain has seen another
/// tool's result. Shared by the run's profile and its tools. The calendar
/// tools that add and remove events take the same rule, except that the
/// calendar's own read doesn't count for them (ADR 0044).
#[derive(Default)]
pub struct RunNotes {
    heard: Mutex<Heard>,
}

#[derive(Default)]
struct Heard {
    /// The person's id and name; `None` for Everyone else and for a typed
    /// question.
    person: Option<(String, String)>,
    said: String,
    /// Another tool ran in the round that is running.
    other_this_round: bool,
    /// The brain has seen another tool's result.
    seen_other: bool,
    /// A tool other than the calendar's read ran in the round that is
    /// running.
    foreign_this_round: bool,
    /// The brain has seen such a tool's result: the calendar writes refuse.
    seen_foreign: bool,
    /// A tool other than the calendar's read, the time and the reminder
    /// tools ran in the round that is running.
    reminder_this_round: bool,
    /// The brain has seen such a tool's result: the reminder tools refuse.
    seen_reminder: bool,
}

impl RunNotes {
    fn heard(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The person the request runs as, and the words the person said.
    pub fn hear(&self, person: Option<(String, String)>, said: &str) {
        let mut heard = self.heard();
        heard.person = person;
        heard.said = said.to_owned();
    }

    /// `name` ran in this round. The note tools, the calendar writes and
    /// the reminder tools return nobody else's text, so they count for no
    /// tier. The calendar's read counts for the note tools only; the time
    /// counts for the note tools and the calendar writes, not the reminder
    /// tools (ADR 0044, ADR 0047).
    pub fn tool_ran(&self, name: &str) {
        if is_note_tool(name)
            || super::calendar::is_write(name)
            || reminders::is_reminder_tool(name)
        {
            return;
        }
        let mut heard = self.heard();
        heard.other_this_round = true;
        if name != super::calendar::EVENTS {
            heard.foreign_this_round = true;
        }
        if name != super::calendar::EVENTS && name != "time" {
            heard.reminder_this_round = true;
        }
    }

    /// The round's results go to the brain: from now on the note tools
    /// refuse, if another tool ran in that round, the calendar writes, if
    /// one other than the calendar's read did, and the reminder tools, if
    /// one other than the calendar's read and the time did.
    pub fn round_done(&self) {
        let mut heard = self.heard();
        if std::mem::take(&mut heard.other_this_round) {
            heard.seen_other = true;
        }
        if std::mem::take(&mut heard.foreign_this_round) {
            heard.seen_foreign = true;
        }
        if std::mem::take(&mut heard.reminder_this_round) {
            heard.seen_reminder = true;
        }
    }

    /// The brain's service searched the web in this round: the brain read
    /// what it found before its calls in this round, so the note tools, the
    /// calendar writes and the reminder tools refuse from now on.
    pub fn service_tools_ran(&self) {
        let mut heard = self.heard();
        heard.seen_other = true;
        heard.seen_foreign = true;
        heard.seen_reminder = true;
    }

    fn refuses(&self) -> bool {
        self.heard().seen_other
    }

    /// The calendar writes refuse: the brain has seen a result other than
    /// the calendar's read.
    pub(super) fn refuses_calendar(&self) -> bool {
        self.heard().seen_foreign
    }

    /// The reminder tools refuse: the brain has seen a result other than the
    /// calendar's read, the time, or a note or reminder tool's (ADR 0047).
    pub(super) fn refuses_reminders(&self) -> bool {
        self.heard().seen_reminder
    }

    /// The person the request runs as, by id and name.
    pub(super) fn person(&self) -> Option<(String, String)> {
        self.heard().person.clone()
    }

    pub(super) fn snapshot(&self) -> (Option<(String, String)>, String) {
        let heard = self.heard();
        (heard.person.clone(), heard.said.clone())
    }
}

/// Whether every word of `note` is a word of `said`, ignoring case and
/// punctuation (ADR 0042). A word with a character of a script written
/// without spaces can't be split out, so it counts when it is part of `said`.
/// A note with no words is not said.
pub fn only_said_words(note: &str, said: &str) -> bool {
    let said = said.to_lowercase();
    let said_words: HashSet<&str> = words(&said).collect();
    let note = note.to_lowercase();
    let mut any = false;
    for word in words(&note) {
        any = true;
        let found = if word.chars().any(unspaced) {
            said.contains(word)
        } else {
            said_words.contains(word)
        };
        if !found {
            return false;
        }
    }
    any
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// The characters of scripts written without spaces between words: Han
/// with its extensions and compatibility forms, kana, and the Thai, Lao,
/// Khmer and Myanmar scripts.
fn unspaced(c: char) -> bool {
    matches!(c as u32,
        0x1000..=0x109F
        | 0x0E00..=0x0EFF
        | 0x1780..=0x17FF
        | 0x1B000..=0x1B0FF
        | 0x2E80..=0x2FDF
        | 0x2F800..=0x2FA1F
        | 0x3005 | 0x3007 | 0x3021..=0x3029
        | 0x3040..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF9F
        | 0x20000..=0x3134F)
}

fn parts(tools: &DeviceTools) -> Result<(Arc<People>, Arc<RunNotes>), String> {
    match (tools.kit.people(), &tools.notes) {
        (Some(people), Some(notes)) => Ok((people.clone(), notes.clone())),
        _ => Err(UNAVAILABLE.into()),
    }
}

/// Counts a refusal by its reason and returns its sentence.
fn refused(tools: &DeviceTools, reason: &'static str, sentence: String) -> String {
    tools.kit.counters().notes_refused(reason);
    sentence
}

fn unknown(id: &str) -> String {
    format!("There is no note {id} in the notes this request can see.")
}

/// Where a note is kept, as a sentence names it: `Anna's notes` or `the
/// notes for everyone`, which says it is shared when the satellite shares
/// notes in its group (ADR 0043).
fn whose(list: &str, person: Option<&(String, String)>, shared: bool) -> String {
    if list == EVERYONE {
        return if shared {
            "the notes for everyone, shared with the satellite group"
        } else {
            "the notes for everyone"
        }
        .into();
    }
    let name = person.map_or("Someone", |(_, name)| name.as_str());
    format!("{name}'s notes")
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A note's text as a result sentence ends it.
fn ends(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

/// `save_note`: keeps what the person asked to remember, or replaces the
/// note named by `replaces`.
pub(super) fn save(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let (people, notes) = parts(tools)?;
    if notes.refuses() {
        return Err(refused(tools, "order", ORDER.into()));
    }
    let (person, said) = notes.snapshot();
    let text = args.text("text").unwrap_or_default().trim();
    if text.is_empty() {
        return Err(refused(tools, "words", WORDS.into()));
    }
    if text.chars().count() > MAX_NOTE {
        return Err(refused(tools, "too_long", TOO_LONG.into()));
    }
    if !only_said_words(text, &said) {
        return Err(refused(tools, "words", WORDS.into()));
    }
    let me = person.as_ref().map(|(id, _)| id.as_str());
    let shared = tools.kit.group().is_some_and(|group| group.shares_notes());
    if let Some(id) = args
        .text("replaces")
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        let Some(old) = people.visible_notes(me).into_iter().find(|n| n.id == id) else {
            return Err(refused(tools, "unknown_note", unknown(id)));
        };
        let whose = whose(&old.list, person.as_ref(), shared);
        people
            .set_note(NoteEdit {
                id: Some(old.id.clone()),
                revision: None,
                list: old.list,
                text: text.to_owned(),
                source: Source::Voice,
            })
            .map_err(|r| r.sentence().to_owned())?;
        return Ok(format!("Replaced {} in {whose}: {}", old.id, ends(text)));
    }
    let list = match (&person, args.text("for")) {
        (Some((id, _)), for_) if for_ != Some("everyone") => id.clone(),
        _ => EVERYONE.to_owned(),
    };
    if people.notes_in(&list).len() >= MAX_NOTES {
        let sentence = format!(
            "{} are full: {MAX_NOTES} notes. Offer to replace or forget one of them.",
            capital(&whose(&list, person.as_ref(), false))
        );
        return Err(refused(tools, "full", sentence));
    }
    let whose = whose(&list, person.as_ref(), shared);
    let note = people
        .set_note(NoteEdit {
            id: None,
            revision: None,
            list,
            text: text.to_owned(),
            source: Source::Voice,
        })
        .map_err(|r| r.sentence().to_owned())?;
    Ok(format!("Saved to {whose} ({}): {}", note.id, ends(text)))
}

/// `forget_note`: removes a note the request can see.
pub(super) fn forget(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let (people, notes) = parts(tools)?;
    if notes.refuses() {
        return Err(refused(tools, "order", ORDER.into()));
    }
    let (person, _) = notes.snapshot();
    let id = args.need_text("id")?.trim();
    let me = person.as_ref().map(|(id, _)| id.as_str());
    let Some(old) = people.visible_notes(me).into_iter().find(|n| n.id == id) else {
        return Err(refused(tools, "unknown_note", unknown(id)));
    };
    people
        .delete_note(&old.id)
        .map_err(|r| r.sentence().to_owned())?;
    let whose = whose(&old.list, person.as_ref(), false);
    Ok(format!(
        "Removed from {whose} ({}): {}",
        old.id,
        ends(&old.text)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_in_the_order_the_person_said_it_is_said() {
        let said = "Remember that the spare key is in the blue pot";
        assert!(only_said_words("the spare key is in the blue pot", said));
        assert!(only_said_words("blue pot key spare", said));
        assert!(only_said_words("The Spare Key, in the BLUE pot.", said));
    }

    #[test]
    fn an_added_word_is_not_said() {
        let said = "the spare key is in the blue pot";
        assert!(!only_said_words(
            "the spare key is in the blue pot near the door",
            said
        ));
        assert!(!only_said_words(
            "the spare key is under the blue pot",
            said
        ));
    }

    #[test]
    fn a_word_does_not_match_inside_another() {
        assert!(!only_said_words(
            "key in the box",
            "the key is inside the box"
        ));
        assert!(only_said_words("key in the box", "the key is in the box"));
    }

    #[test]
    fn a_german_note_may_reorder_the_words_it_was_said_in() {
        let said = "Merk dir, dass der Ersatzschlüssel im blauen Topf ist";
        assert!(only_said_words(
            "der Ersatzschlüssel ist im blauen Topf",
            said
        ));
        assert!(!only_said_words(
            "der Ersatzschlüssel ist im roten Topf",
            said
        ));
    }

    #[test]
    fn a_script_without_spaces_counts_as_part_of_the_request() {
        let said = "鍵は青い鍋の中にあります";
        assert!(only_said_words("鍵は青い鍋の中", said));
        assert!(!only_said_words("鍵は赤い鍋の中", said));
        let said = "备用钥匙在蓝色的锅里";
        assert!(only_said_words("备用钥匙在蓝色的锅里", said));
        assert!(!only_said_words("备用钥匙在红色的锅里", said));
    }

    #[test]
    fn digits_are_words_too() {
        assert!(only_said_words("the code is 4711", "what is the code 4711"));
        assert!(!only_said_words(
            "the code is 4712",
            "what is the code 4711"
        ));
    }

    #[test]
    fn a_note_with_no_words_is_not_said() {
        assert!(!only_said_words("  ,  ", "anything at all"));
        assert!(!only_said_words("", "anything at all"));
    }

    #[test]
    fn the_round_rule_refuses_once_another_tools_result_reached_the_brain() {
        let notes = RunNotes::default();
        assert!(!notes.refuses());
        notes.round_done();
        assert!(!notes.refuses(), "a round with no other tool is no result");
        notes.tool_ran("weather");
        assert!(!notes.refuses(), "the same round is still allowed");
        notes.round_done();
        assert!(notes.refuses());
        assert!(notes.refuses_calendar());
    }

    #[test]
    fn the_calendar_read_stops_notes_but_not_calendar_writes() {
        let notes = RunNotes::default();
        notes.tool_ran("calendar_events");
        notes.round_done();
        assert!(notes.refuses(), "event text is another tool's result");
        assert!(!notes.refuses_calendar(), "read, then add, is allowed");
        notes.tool_ran("weather");
        notes.round_done();
        assert!(notes.refuses_calendar());
    }

    #[test]
    fn note_tools_and_calendar_writes_do_not_stop_each_other() {
        let notes = RunNotes::default();
        for name in [
            "save_note",
            "forget_note",
            "add_event",
            "remove_added_event",
        ] {
            notes.tool_ran(name);
        }
        notes.round_done();
        assert!(!notes.refuses());
        assert!(!notes.refuses_calendar());
    }

    #[test]
    fn a_web_search_by_the_service_stops_both() {
        let notes = RunNotes::default();
        notes.service_tools_ran();
        assert!(notes.refuses());
        assert!(notes.refuses_calendar());
    }

    #[test]
    fn a_run_hears_its_person_and_the_words() {
        let notes = RunNotes::default();
        notes.hear(Some(("p1".into(), "Anna".into())), "my key is blue");
        let (person, said) = notes.snapshot();
        assert_eq!(person, Some(("p1".into(), "Anna".into())));
        assert_eq!(said, "my key is blue");
    }
}
