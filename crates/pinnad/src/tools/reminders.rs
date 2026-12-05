//! The reminder tools (ADR 0047): `set_reminder`, `list_reminders` and
//! `cancel_reminder`. The brain sets reminders and alarms for the person a
//! request runs as, or for everyone, and lists and cancels those the request
//! sees. A reminder's words are recorded in the satellite's voice before the
//! tool answers, and they follow the note tools' rule: only words the person
//! said, and no result seen first but the calendar's read and the time.

use std::sync::Arc;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use super::notes::{RunNotes, only_said_words};
use super::{Args, DeviceTools};
use crate::people::notes::{EVERYONE, Source};
use crate::reminders::{MAX_AUDIO, MAX_TEXT, NewReminder, Reminders, Repeat, describe};
use crate::standalone::ack::synthesise;

pub const SET: &str = "set_reminder";
pub const LIST: &str = "list_reminders";
pub const CANCEL: &str = "cancel_reminder";

const ORDER: &str = "Reminders change only on what the person says, before other tools answer; only the calendar and the time may answer first. Ask them to say it again.";
const NO_ZONE: &str = "Set the satellite's time zone under System first.";
const BAD_TIME: &str = "at must be a local date and time, such as 2026-12-05T18:00.";
const WORDS: &str =
    "A reminder's words are only words the person said in this request. Use their words.";
const TOO_LONG: &str = "A reminder's words have 1 to 200 characters.";
const NOT_RECORDED: &str = "The voice service couldn't record the words. Try again.";
const UNAVAILABLE: &str = "Reminders aren't available on this satellite.";

pub fn is_reminder_tool(name: &str) -> bool {
    name == SET || name == LIST || name == CANCEL
}

/// The satellite's zone, when the owner set one that exists.
fn zone(tools: &DeviceTools) -> Option<TimeZone> {
    let name = tools.status.borrow().settings.time_zone.clone()?;
    TimeZone::get(name.trim()).ok()
}

/// `2026-12-05T18:00`, with seconds, or a space for the `T`.
fn parse_at(text: &str) -> Option<DateTime> {
    text.trim().replacen(' ', "T", 1).parse().ok()
}

fn parts(tools: &DeviceTools) -> Result<(Arc<Reminders>, Arc<RunNotes>), String> {
    match (tools.kit.reminders(), &tools.notes) {
        (Some(store), Some(notes)) => Ok((store.clone(), notes.clone())),
        _ => Err(UNAVAILABLE.into()),
    }
}

/// Counts a refusal by its reason and returns its sentence.
fn refused(tools: &DeviceTools, reason: &'static str, sentence: impl Into<String>) -> String {
    tools.kit.counters().reminders_refused(reason);
    sentence.into()
}

/// `set_reminder`: sets a reminder with the person's words, or an alarm.
pub(super) async fn set(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let (store, notes) = parts(tools)?;
    let Some(zone) = zone(tools) else {
        return Err(refused(tools, "no_time_zone", NO_ZONE));
    };
    if notes.refuses_reminders() {
        return Err(refused(tools, "order", ORDER));
    }
    let Some(at) = parse_at(args.text("at").unwrap_or("")) else {
        return Err(refused(tools, "bad_time", BAD_TIME));
    };
    let repeat = Repeat::parse(args.text("repeat").unwrap_or(""))
        .map_err(|why| refused(tools, "bad_time", why))?;
    let (person, said) = notes.snapshot();
    let text = match args.text("text") {
        None => None,
        Some(text) => {
            let text = text.trim();
            if text.is_empty() || text.chars().count() > MAX_TEXT {
                return Err(refused(tools, "too_long", TOO_LONG));
            }
            if !only_said_words(text, &said) {
                return Err(refused(tools, "words", WORDS));
            }
            Some(text)
        }
    };
    let (list, whose) = match (&person, args.text("for")) {
        (Some((id, name)), for_) if for_ != Some("everyone") => (id.clone(), name.clone()),
        _ => (EVERYONE.to_owned(), "everyone".to_owned()),
    };
    let audio = match (text, &tools.live.speech) {
        (Some(text), Some(speech)) => {
            match synthesise(speech.tts.as_ref(), text, MAX_AUDIO).await {
                Ok(audio) => Some(audio),
                Err(why) => {
                    tracing::warn!("a reminder's words were not recorded: {why}");
                    return Err(refused(tools, "not_recorded", NOT_RECORDED));
                }
            }
        }
        (Some(_), None) => return Err(refused(tools, "not_recorded", NOT_RECORDED)),
        (None, _) => None,
    };
    let now = Timestamp::now().to_zoned(zone);
    let new = NewReminder {
        list,
        at,
        repeat,
        text: text.map(str::to_owned),
        audio,
        source: Source::Voice,
    };
    match store.add(new, &now) {
        Ok(reminder) => Ok(describe(&reminder, &whose)),
        Err(refusal) => Err(refused(tools, refusal.reason.label(), refusal.sentence)),
    }
}

/// `list_reminders`: the reminders and alarms the request sees, in the order
/// they come due.
pub(super) fn list(tools: &DeviceTools) -> Result<String, String> {
    let (store, notes) = parts(tools)?;
    let (person, _) = notes.snapshot();
    let name = person
        .as_ref()
        .map_or("everyone", |(_, name)| name.as_str());
    let me = person.as_ref().map(|(id, _)| id.as_str());
    let lines: Vec<String> = store
        .visible(me)
        .iter()
        .map(|r| {
            let whose = if r.list == EVERYONE { "everyone" } else { name };
            let mut line = describe(r, whose);
            if r.missed_unix_ms.is_some() {
                line.push_str(" Missed.");
            }
            line
        })
        .collect();
    if lines.is_empty() {
        return Ok("No reminders.".into());
    }
    Ok(lines.join("\n"))
}

/// `cancel_reminder`: removes a reminder or alarm the request sees.
pub(super) fn cancel(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let (store, notes) = parts(tools)?;
    if notes.refuses_reminders() {
        return Err(refused(tools, "order", ORDER));
    }
    let (person, _) = notes.snapshot();
    let me = person.as_ref().map(|(id, _)| id.as_str());
    let id = args.need_text("id")?.trim();
    match store.cancel_visible(id, me) {
        Ok(reminder) => Ok(format!("Cancelled reminder {}.", reminder.id)),
        Err(refusal) => Err(refused(tools, refusal.reason.label(), refusal.sentence)),
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use futures::future::BoxFuture;
    use jiff::civil::Date;
    use pinna_assist::error::{ProviderError, Reason, Slot};
    use pinna_assist::pipeline::Speech;
    use pinna_assist::presets::PresetId;
    use pinna_assist::reply::{AudioBody, AudioKind, SpeechAudio};
    use pinna_assist::tts::Tts;
    use pinna_mcp::ToolSet;
    use serde_json::json;
    use tokio::sync::{mpsc, watch};

    use super::*;
    use crate::metrics::Counters;
    use crate::people::{Paths, People, PersonEdit};
    use crate::standalone::AssistLive;
    use crate::tools::{Caller, Surface, ToolKit};
    use crate::voice::{RunId, Snapshot};

    /// Speaks `audio:<words>`, or fails when asked to.
    #[derive(Default)]
    struct FakeTts {
        fail: bool,
    }

    impl Tts for FakeTts {
        fn speak<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<SpeechAudio, ProviderError>> {
            let result = if self.fail {
                Err(ProviderError::new(
                    Slot::Tts,
                    PresetId::OpenAi,
                    Reason::Http(503),
                ))
            } else {
                let audio = Bytes::from(format!("audio:{text}"));
                Ok(SpeechAudio {
                    kind: AudioKind::Ack,
                    mime: Some("audio/mpeg".into()),
                    body: AudioBody::Stream(Box::pin(futures::stream::iter([Ok(audio)]))),
                })
            };
            Box::pin(std::future::ready(result))
        }
    }

    struct Rig {
        tools: DeviceTools,
        notes: Arc<RunNotes>,
        store: Arc<Reminders>,
        /// The people's ids, in the order their names were given.
        people: Vec<String>,
        counters: Counters,
        _dir: tempfile::TempDir,
    }

    /// A standalone run over a satellite whose zone is `zone`, with people
    /// `names`. The run is `person` (an index into `names`) or a typed
    /// question, and hears `said`. `speech` is the satellite's voice.
    fn run_rig(
        zone: Option<&str>,
        names: &[&str],
        person: Option<usize>,
        said: &str,
        speech: Option<FakeTts>,
    ) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let people = People::open(
            &Paths::beside(&dir.path().join("settings.toml")),
            "/nonexistent/speaker.onnx".into(),
        );
        let mut who = Vec::new();
        for name in names {
            let saved = people
                .set_person(PersonEdit {
                    id: None,
                    revision: 0,
                    name: (*name).into(),
                    instructions: String::new(),
                })
                .unwrap();
            who.push((saved.id, saved.name));
        }
        let store = Arc::new(Reminders::open(
            &dir.path().join("reminders.toml"),
            &dir.path().join("reminders"),
            people.clone(),
        ));
        let counters = Counters::default();
        let kit = ToolKit::new(counters.clone())
            .with_people(people.clone())
            .with_reminders(store.clone());
        let notes = Arc::new(RunNotes::default());
        notes.hear(person.map(|i| who[i].clone()), said);
        let mut snapshot = Snapshot::default();
        snapshot.settings.time_zone = zone.map(str::to_owned);
        let mut live = AssistLive::empty();
        live.speech = speech.map(|tts| Speech {
            tts: Arc::new(tts),
            preset: PresetId::OpenAi,
        });
        let (inputs, _rx) = mpsc::channel(64);
        let tools = DeviceTools::new(
            &kit,
            inputs,
            watch::channel(snapshot).1,
            Arc::new(live),
            Surface::Run,
            Caller::Run(RunId(1)),
        )
        .with_notes(notes.clone());
        Rig {
            tools,
            notes,
            store,
            people: who.into_iter().map(|(id, _)| id).collect(),
            counters,
            _dir: dir,
        }
    }

    /// Tomorrow at 18:00 as the tool takes it, a day ahead of any clock.
    fn tomorrow() -> String {
        let day: Date = Timestamp::now()
            .to_zoned(TimeZone::UTC)
            .date()
            .tomorrow()
            .unwrap();
        format!("{day}T18:00")
    }

    /// Whether the refusals counted under `reason` are `times` in all.
    fn counted(rig: &Rig, reason: &str, times: usize) -> bool {
        let line = format!("pinna_reminders_refused_total{{reason=\"{reason}\"}} {times}");
        rig.counters
            .reminders_refused_text()
            .lines()
            .any(|l| l == line)
    }

    #[tokio::test]
    async fn no_time_zone_is_refused_and_counted() {
        let rig = run_rig(
            None,
            &["Anna"],
            Some(0),
            "call the plumber",
            Some(FakeTts::default()),
        );
        let out = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "text": "call the plumber"}))
            .await;
        assert!(out.is_error);
        assert_eq!(out.text, NO_ZONE);
        assert!(counted(&rig, "no_time_zone", 1));
        assert!(rig.store.all().is_empty());
    }

    #[tokio::test]
    async fn a_blank_zone_is_no_zone_and_utc_is_a_zone() {
        let rig = run_rig(Some("  "), &["Anna"], Some(0), "call", None);
        assert!(
            rig.tools
                .call(SET, json!({"at": tomorrow()}))
                .await
                .is_error
        );
        let rig = run_rig(Some("UTC"), &["Anna"], Some(0), "call", None);
        let out = rig.tools.call(SET, json!({"at": tomorrow()})).await;
        assert!(!out.is_error, "{}", out.text);
    }

    #[tokio::test]
    async fn words_are_recorded_and_read_back_for_the_person() {
        let rig = run_rig(
            Some("Europe/Berlin"),
            &["Anna"],
            Some(0),
            "remind me to call the plumber",
            Some(FakeTts::default()),
        );
        let out = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "text": "call the plumber"}))
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.starts_with("Reminder r1 for Anna, "),
            "{}",
            out.text
        );
        assert!(out.text.ends_with(": call the plumber."), "{}", out.text);
        let saved = rig.store.all();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].list, rig.people[0]);
        assert_eq!(saved[0].source, Source::Voice);
        assert!(rig.store.audio_path("r1").is_some());
    }

    #[tokio::test]
    async fn an_alarm_needs_no_recording() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "wake me", None);
        let out = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "repeat": "weekdays"}))
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text
                .starts_with("Alarm r1 for Anna, on weekdays at 18:00")
        );
        assert_eq!(rig.store.all()[0].repeat, Repeat::Weekdays);
        assert!(rig.store.all()[0].text.is_none());
    }

    #[tokio::test]
    async fn words_the_person_did_not_say_are_refused() {
        let rig = run_rig(
            Some("Europe/Berlin"),
            &["Anna"],
            Some(0),
            "remind me to call",
            Some(FakeTts::default()),
        );
        let out = rig
            .tools
            .call(
                SET,
                json!({"at": tomorrow(), "text": "call the electrician"}),
            )
            .await;
        assert_eq!(out.text, WORDS);
        assert!(counted(&rig, "words", 1));
        assert!(rig.store.all().is_empty());
    }

    #[tokio::test]
    async fn a_bad_time_or_repeat_is_refused() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "wake me", None);
        for args in [
            json!({"at": "tomorrow at six"}),
            json!({"at": "2026-02-30T18:00"}),
            json!({"at": tomorrow(), "repeat": "funday"}),
        ] {
            assert!(rig.tools.call(SET, args).await.is_error);
        }
        assert!(counted(&rig, "bad_time", 3));
        assert!(rig.store.all().is_empty());
    }

    #[tokio::test]
    async fn a_time_takes_seconds_or_a_space() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "wake me", None);
        let day = tomorrow().replace('T', " ");
        let out = rig
            .tools
            .call(SET, json!({"at": format!("{day}:30")}))
            .await;
        assert!(!out.is_error, "{}", out.text);
    }

    #[tokio::test]
    async fn words_must_be_present_and_short() {
        let rig = run_rig(
            Some("Europe/Berlin"),
            &["Anna"],
            Some(0),
            "remind me",
            Some(FakeTts::default()),
        );
        for text in ["   ".to_owned(), "a".repeat(MAX_TEXT + 1)] {
            let out = rig
                .tools
                .call(SET, json!({"at": tomorrow(), "text": text}))
                .await;
            assert_eq!(out.text, TOO_LONG);
        }
        assert!(counted(&rig, "too_long", 2));
        assert!(rig.store.all().is_empty());
    }

    #[tokio::test]
    async fn an_earlier_result_stops_a_reminder_but_not_the_time_or_calendar() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "remind me", None);
        rig.notes.tool_ran("weather");
        rig.notes.round_done();
        let out = rig.tools.call(SET, json!({"at": tomorrow()})).await;
        assert_eq!(out.text, ORDER);
        assert!(counted(&rig, "order", 1));
        assert!(rig.store.all().is_empty());

        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "remind me", None);
        rig.notes.tool_ran("time");
        rig.notes.tool_ran("calendar_events");
        rig.notes.round_done();
        let out = rig.tools.call(SET, json!({"at": tomorrow()})).await;
        assert!(!out.is_error, "{}", out.text);
    }

    #[tokio::test]
    async fn reminder_tools_in_an_earlier_round_do_not_block() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "remind me", None);
        assert!(
            !rig.tools
                .call(SET, json!({"at": tomorrow()}))
                .await
                .is_error
        );
        rig.notes.round_done();
        assert!(!rig.tools.call(LIST, json!({})).await.is_error);
        rig.notes.round_done();
        let out = rig.tools.call(SET, json!({"at": tomorrow()})).await;
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(rig.store.all().len(), 2);
    }

    #[tokio::test]
    async fn for_everyone_and_a_run_without_a_person_set_for_everyone() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "remind me", None);
        let out = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "for": "everyone"}))
            .await;
        assert!(
            out.text.starts_with("Alarm r1 for everyone, "),
            "{}",
            out.text
        );
        assert_eq!(rig.store.all()[0].list, EVERYONE);

        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], None, "remind me", None);
        let out = rig.tools.call(SET, json!({"at": tomorrow()})).await;
        assert!(
            out.text.starts_with("Alarm r1 for everyone, "),
            "{}",
            out.text
        );
        assert_eq!(rig.store.all()[0].list, EVERYONE);
    }

    #[tokio::test]
    async fn a_recording_that_fails_sets_nothing() {
        let rig = run_rig(
            Some("Europe/Berlin"),
            &["Anna"],
            Some(0),
            "call the plumber",
            Some(FakeTts { fail: true }),
        );
        let out = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "text": "call the plumber"}))
            .await;
        assert_eq!(out.text, NOT_RECORDED);
        assert!(counted(&rig, "not_recorded", 1));
        assert!(rig.store.all().is_empty());
    }

    #[tokio::test]
    async fn a_request_lists_and_cancels_only_what_it_sees() {
        let rig = run_rig(
            Some("Europe/Berlin"),
            &["Anna", "Bob"],
            Some(0),
            "remind me",
            None,
        );
        let now = Timestamp::now().to_zoned(TimeZone::UTC);
        let at = Timestamp::now()
            .to_zoned(TimeZone::UTC)
            .date()
            .tomorrow()
            .unwrap()
            .at(7, 0, 0, 0);
        let mine = rig
            .tools
            .call(SET, json!({"at": tomorrow(), "for": "me"}))
            .await;
        assert!(!mine.is_error, "{}", mine.text);
        rig.tools
            .call(SET, json!({"at": tomorrow(), "for": "everyone"}))
            .await;
        let bobs = rig
            .store
            .add(
                NewReminder {
                    list: rig.people[1].clone(),
                    at,
                    repeat: Repeat::Once,
                    text: None,
                    audio: None,
                    source: Source::Voice,
                },
                &now,
            )
            .unwrap();

        let listed = rig.tools.call(LIST, json!({})).await.text;
        assert_eq!(listed.lines().count(), 2, "{listed}");
        assert!(listed.contains("Alarm r1 for Anna"), "{listed}");
        assert!(listed.contains("Alarm r2 for everyone"), "{listed}");
        assert!(!listed.contains(&bobs.id), "{listed}");

        let out = rig.tools.call(CANCEL, json!({"id": bobs.id})).await;
        assert!(out.is_error);
        assert_eq!(
            out.text,
            format!(
                "There is no reminder {}. list_reminders lists them.",
                bobs.id
            )
        );
        assert!(counted(&rig, "unknown_reminder", 1));
        assert_eq!(rig.store.all().len(), 3);

        let out = rig.tools.call(CANCEL, json!({"id": "r1"})).await;
        assert_eq!(out.text, "Cancelled reminder r1.");
        assert_eq!(rig.store.all().len(), 2);
    }

    #[tokio::test]
    async fn an_empty_request_lists_no_reminders() {
        let rig = run_rig(Some("Europe/Berlin"), &["Anna"], Some(0), "remind me", None);
        let out = rig.tools.call(LIST, json!({})).await;
        assert_eq!(out.text, "No reminders.");
    }
}
