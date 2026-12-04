use super::*;
use crate::people::{Paths, PersonEdit};
use std::os::unix::fs::PermissionsExt;

const UTC_MORNING: &str = "2026-12-01T12:00:00Z";

struct Rig {
    dir: tempfile::TempDir,
    people: Arc<People>,
    reminders: Reminders,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let people = open_people(dir.path());
        let reminders = open_reminders(dir.path(), people.clone());
        Self {
            dir,
            people,
            reminders,
        }
    }

    fn person(&self, name: &str) -> String {
        self.people
            .set_person(PersonEdit {
                id: None,
                revision: 0,
                name: name.into(),
                instructions: String::new(),
            })
            .unwrap()
            .id
    }

    fn recording(&self, id: &str) -> PathBuf {
        self.dir.path().join("reminders").join(format!("{id}.mp3"))
    }
}

fn open_people(dir: &Path) -> Arc<People> {
    People::open(
        &Paths::beside(&dir.join("settings.toml")),
        "/nonexistent/speaker.onnx".into(),
    )
}

fn open_reminders(dir: &Path, people: Arc<People>) -> Reminders {
    Reminders::open(&dir.join("reminders.toml"), &dir.join("reminders"), people)
}

fn civil(text: &str) -> DateTime {
    text.parse().unwrap()
}

fn instant(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn utc(text: &str) -> Zoned {
    instant(text).to_zoned(TimeZone::UTC)
}

fn words(list: &str, at: &str, repeat: Repeat, text: &str) -> NewReminder {
    NewReminder {
        list: list.into(),
        at: civil(at),
        repeat,
        text: Some(text.into()),
        audio: Some(vec![7; 10]),
        source: Source::Voice,
    }
}

fn alarm(list: &str, at: &str, repeat: Repeat) -> NewReminder {
    NewReminder {
        list: list.into(),
        at: civil(at),
        repeat,
        text: None,
        audio: None,
        source: Source::Dashboard,
    }
}

fn sentence<T: std::fmt::Debug>(result: Result<T, Refused>) -> String {
    result.unwrap_err().sentence
}

#[test]
fn a_reminder_keeps_its_words_and_recording_within_the_limits() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    let at = "2026-12-05T18:00";

    let long = "é".repeat(MAX_TEXT + 1);
    assert_eq!(
        sentence(
            rig.reminders
                .add(words(EVERYONE, at, Repeat::Once, &long), &now)
        ),
        "A reminder's words have 1 to 200 characters."
    );
    assert_eq!(
        sentence(
            rig.reminders
                .add(words(EVERYONE, at, Repeat::Once, "  \n "), &now)
        ),
        "A reminder's words have 1 to 200 characters."
    );
    let trimmed = rig
        .reminders
        .add(
            words(EVERYONE, at, Repeat::Once, "  call the plumber \n"),
            &now,
        )
        .unwrap();
    assert_eq!(trimmed.text.as_deref(), Some("call the plumber"));
    assert!(rig.recording(&trimmed.id).exists());

    let mut silent = words(EVERYONE, at, Repeat::Once, "no voice");
    silent.audio = None;
    assert_eq!(
        sentence(rig.reminders.add(silent, &now)),
        "The voice service couldn't record the words. Try again."
    );
    let mut loud = words(EVERYONE, at, Repeat::Once, "too loud");
    loud.audio = Some(vec![0; MAX_AUDIO + 1]);
    assert_eq!(
        sentence(rig.reminders.add(loud, &now)),
        "A reminder's recording can be at most 200 kB. Shorten the words."
    );
    let mut fits = words(EVERYONE, at, Repeat::Once, "just fits");
    fits.audio = Some(vec![0; MAX_AUDIO]);
    assert!(rig.reminders.add(fits, &now).is_ok());
}

#[test]
fn the_satellite_holds_thirty_reminders_and_alarms() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    for n in 0..MAX_REMINDERS {
        rig.reminders
            .add(
                alarm(
                    EVERYONE,
                    &format!("2026-12-05T{:02}:00", 6 + n % 12),
                    Repeat::Daily,
                ),
                &now,
            )
            .unwrap();
    }
    assert_eq!(
        sentence(
            rig.reminders
                .add(alarm(EVERYONE, "2026-12-06T07:00", Repeat::Once), &now)
        ),
        "The satellite holds 30 reminders and alarms. Cancel one first."
    );
    // Missed ones take up room too.
    let first = rig.reminders.all()[0].id.clone();
    rig.reminders.rang(
        &first,
        false,
        instant("2026-12-05T23:00:00Z"),
        &TimeZone::UTC,
    );
    assert_eq!(rig.reminders.all().len(), MAX_REMINDERS);
}

#[test]
fn ids_are_never_reused() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    let first = rig
        .reminders
        .add(alarm(EVERYONE, "2026-12-05T06:00", Repeat::Once), &now)
        .unwrap();
    let second = rig
        .reminders
        .add(alarm(EVERYONE, "2026-12-05T07:00", Repeat::Once), &now)
        .unwrap();
    assert_eq!((first.id.as_str(), second.id.as_str()), ("r1", "r2"));
    rig.reminders.delete("r2").unwrap();
    let third = rig
        .reminders
        .add(alarm(EVERYONE, "2026-12-05T08:00", Repeat::Once), &now)
        .unwrap();
    assert_eq!(third.id, "r3");
    assert_eq!(rig.reminders.delete("r9").unwrap(), None);
}

#[test]
fn an_edit_needs_the_current_revision() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    let r1 = rig
        .reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "old"),
            &now,
        )
        .unwrap();
    assert_eq!(r1.revision, 1);

    assert_eq!(
        sentence(rig.reminders.edit(
            "r1",
            0,
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "new"),
            &now
        )),
        "Someone changed reminder r1 since you opened it. Reload to see the change."
    );
    let edited = rig
        .reminders
        .edit(
            "r1",
            1,
            words(EVERYONE, "2026-12-05T19:00", Repeat::Once, "new"),
            &now,
        )
        .unwrap();
    assert_eq!((edited.revision, edited.at), (2, civil("2026-12-05T19:00")));
    assert_eq!(edited.text.as_deref(), Some("new"));

    assert_eq!(
        sentence(rig.reminders.edit(
            "r9",
            1,
            alarm(EVERYONE, "2026-12-05T19:00", Repeat::Once),
            &now
        )),
        "There is no reminder r9. list_reminders lists them."
    );
    // An edit to an alarm drops the recording.
    rig.reminders
        .edit(
            "r1",
            2,
            alarm(EVERYONE, "2026-12-05T19:00", Repeat::Once),
            &now,
        )
        .unwrap();
    assert!(!rig.recording("r1").exists());
}

#[test]
fn a_list_must_be_everyone_or_someone_on_the_list() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    assert_eq!(
        sentence(
            rig.reminders
                .add(alarm("p9", "2026-12-05T06:00", Repeat::Once), &now)
        ),
        "There is no such list. Choose everyone or a person on the list."
    );
}

#[test]
fn a_repeat_parses_and_reads_back() {
    let cases = [
        ("", Repeat::Once, "once", ""),
        ("none", Repeat::Once, "once", ""),
        ("daily", Repeat::Daily, "daily", "every day"),
        ("Weekdays", Repeat::Weekdays, "weekdays", "on weekdays"),
        ("weekends", Repeat::Weekends, "weekends", "on weekends"),
        (
            "Monday, wed fri",
            Repeat::Days(0b0001_0101),
            "mon,wed,fri",
            "every Monday, Wednesday and Friday",
        ),
        (
            "Sunday monday",
            Repeat::Days(0b0100_0001),
            "mon,sun",
            "every Monday and Sunday",
        ),
        ("tue", Repeat::Days(0b0000_0010), "tue", "every Tuesday"),
    ];
    for (text, repeat, stored, label) in cases {
        let parsed = Repeat::parse(text).unwrap();
        assert_eq!(parsed, repeat, "{text}");
        assert_eq!(parsed.as_str(), stored, "{text}");
        assert_eq!(parsed.label(), label, "{text}");
        assert_eq!(Repeat::parse(&parsed.as_str()).unwrap(), parsed);
    }
    assert!(
        Repeat::parse("fortnightly")
            .unwrap_err()
            .contains("fortnightly")
    );
    assert!(Repeat::parse(" , ").is_err());
    assert_eq!(
        Repeat::parse("Monday and Friday").unwrap_err(),
        "There is no day called and. Say days such as Monday and Friday, or daily, weekdays or weekends."
    );
}

#[test]
fn a_one_off_in_the_past_is_refused() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    assert_eq!(
        sentence(
            rig.reminders
                .add(alarm(EVERYONE, "2026-12-01T11:59", Repeat::Once), &now)
        ),
        "That time has passed."
    );
    assert_eq!(
        sentence(
            rig.reminders
                .add(alarm(EVERYONE, "2026-12-01T12:00", Repeat::Once), &now)
        ),
        "That time has passed."
    );
}

#[test]
fn a_repeat_starts_on_its_first_day_and_never_in_the_past() {
    let rig = Rig::new();
    // Friday 4 December 2026, 10:00.
    let now = utc("2026-12-04T10:00:00Z");
    let start = |at: &str, repeat| {
        rig.reminders
            .add(alarm(EVERYONE, at, repeat), &now)
            .unwrap()
            .at
    };

    // Today's 08:00 has passed.
    assert_eq!(
        start("2026-12-04T08:00", Repeat::Daily),
        civil("2026-12-05T08:00")
    );
    // A Monday-only repeat set on Wednesday starts on the next Monday.
    assert_eq!(
        start("2026-12-02T08:00", Repeat::Days(0b0000_0001)),
        civil("2026-12-07T08:00")
    );
    // A date long past still starts on the next weekday that is still ahead.
    assert_eq!(
        start("2020-01-01T08:00", Repeat::Weekdays),
        civil("2026-12-07T08:00")
    );
    // Today's time still ahead is kept.
    assert_eq!(
        start("2026-12-04T18:00", Repeat::Weekdays),
        civil("2026-12-04T18:00")
    );
}

#[test]
fn a_reminder_is_refused_beyond_366_days() {
    let rig = Rig::new();
    let now = utc(UTC_MORNING);
    assert!(
        rig.reminders
            .add(alarm(EVERYONE, "2027-12-02T12:00", Repeat::Once), &now)
            .is_ok()
    );
    assert_eq!(
        sentence(
            rig.reminders
                .add(alarm(EVERYONE, "2027-12-03T12:00", Repeat::Once), &now)
        ),
        "A reminder can be at most 366 days ahead."
    );
}

#[test]
fn a_daylight_saving_gap_and_fold_follow_the_zone() {
    let rig = Rig::new();
    let cet = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();

    // Clocks jump from 02:00 to 03:00 on 29 March 2026: 02:30 comes due at 03:30 CEST.
    let now = instant("2026-03-28T12:00:00Z").to_zoned(cet.clone());
    let gap = rig
        .reminders
        .add(alarm(EVERYONE, "2026-03-29T02:30", Repeat::Once), &now)
        .unwrap();
    // The reminder keeps the time it was set for: only the instant moves.
    assert_eq!(gap.at, civil("2026-03-29T02:30"));
    assert_eq!(schedule::due(gap.at, &cet), instant("2026-03-29T01:30:00Z"));
    assert_eq!(
        rig.reminders
            .next_due(instant("2026-03-28T12:00:00Z"), &cet)
            .unwrap()
            .0,
        instant("2026-03-29T01:30:00Z")
    );

    // Clocks fall back from 03:00 to 02:00 on 25 October 2026: 02:30 occurs twice and comes due the first time.
    let now = instant("2026-10-24T12:00:00Z").to_zoned(cet.clone());
    let fold = rig
        .reminders
        .add(alarm(EVERYONE, "2026-10-25T02:30", Repeat::Once), &now)
        .unwrap();
    assert_eq!(
        schedule::due(fold.at, &cet),
        instant("2026-10-25T00:30:00Z")
    );
}

#[test]
fn tend_rings_what_comes_due_while_watching() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    let words_r1 = rig
        .reminders
        .add(
            words(
                EVERYONE,
                "2026-12-05T18:00",
                Repeat::Once,
                "call the plumber",
            ),
            &now,
        )
        .unwrap();
    let alarm_r2 = rig
        .reminders
        .add(alarm(EVERYONE, "2026-12-05T18:00", Repeat::Once), &now)
        .unwrap();
    assert_eq!((words_r1.id.as_str(), alarm_r2.id.as_str()), ("r1", "r2"));

    let watched = instant("2026-12-05T17:00:00Z");
    let tz = TimeZone::UTC;
    let tended = rig
        .reminders
        .tend(instant("2026-12-05T18:00:30Z"), &tz, watched);
    // The alarm comes first at the same instant.
    assert_eq!(tended.ring, ["r2", "r1"]);
    // Until it is rung, it keeps ringing.
    assert_eq!(
        rig.reminders
            .tend(instant("2026-12-05T18:00:40Z"), &tz, watched)
            .ring,
        ["r2", "r1"]
    );
}

#[test]
fn tend_rings_a_recent_reminder_that_came_due_before_watching_and_misses_the_rest() {
    let tz = TimeZone::UTC;
    let watched = instant("2026-12-05T18:01:00Z");
    let setup = || {
        let rig = Rig::new();
        let now = utc("2026-12-05T17:00:00Z");
        rig.reminders
            .add(
                words(
                    EVERYONE,
                    "2026-12-05T18:00",
                    Repeat::Once,
                    "call the plumber",
                ),
                &now,
            )
            .unwrap();
        rig.reminders
            .add(alarm(EVERYONE, "2026-12-05T18:00", Repeat::Once), &now)
            .unwrap();
        rig
    };

    // Three minutes late: both ring.
    let rig = setup();
    assert_eq!(
        rig.reminders
            .tend(instant("2026-12-05T18:03:00Z"), &tz, watched)
            .ring,
        ["r2", "r1"]
    );

    // Thirty minutes late: the reminder is missed, the alarm still rings.
    let rig = setup();
    let tended = rig
        .reminders
        .tend(instant("2026-12-05T18:30:00Z"), &tz, watched);
    assert_eq!(
        (tended.ring.as_slice(), tended.missed.as_slice()),
        (&["r2".to_owned()][..], &["r1".to_owned()][..])
    );
    let r1 = rig.reminders.get("r1").unwrap();
    assert_eq!(
        r1.missed_unix_ms,
        Some(instant("2026-12-05T18:00:00Z").as_millisecond() as u64)
    );
    assert_eq!(r1.at, civil("2026-12-05T18:00"));
    assert_eq!(rig.reminders.missed_count(), 1);

    // Two hours late: the alarm is missed too, and nothing rings.
    let rig = setup();
    let tended = rig
        .reminders
        .tend(instant("2026-12-05T20:00:00Z"), &tz, watched);
    assert!(tended.ring.is_empty());
    assert_eq!(tended.missed, ["r1", "r2"]);
    assert_eq!(rig.reminders.missed_count(), 1);
}

#[test]
fn a_reminder_two_days_late_is_dropped_with_its_recording() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    rig.reminders
        .add(
            words(
                EVERYONE,
                "2026-12-05T18:00",
                Repeat::Once,
                "call the plumber",
            ),
            &now,
        )
        .unwrap();
    assert!(rig.recording("r1").exists());

    let tended = rig.reminders.tend(
        instant("2026-12-07T18:30:00Z"),
        &TimeZone::UTC,
        instant("2026-12-07T18:01:00Z"),
    );
    assert_eq!(tended.dropped, ["r1"]);
    assert!(rig.reminders.all().is_empty());
    assert!(!rig.recording("r1").exists());
}

#[test]
fn a_repeat_off_for_a_week_is_missed_once_and_moves_on() {
    let rig = Rig::new();
    let now = utc("2026-12-01T07:00:00Z");
    rig.reminders
        .add(
            words(
                EVERYONE,
                "2026-12-01T08:00",
                Repeat::Daily,
                "take the pills",
            ),
            &now,
        )
        .unwrap();

    // Switched on again on 8 December at 09:59.
    let tended = rig.reminders.tend(
        instant("2026-12-08T10:00:00Z"),
        &TimeZone::UTC,
        instant("2026-12-08T09:59:00Z"),
    );
    assert_eq!(tended.missed, ["r1"]);
    let r1 = rig.reminders.get("r1").unwrap();
    assert_eq!(r1.at, civil("2026-12-09T08:00"));
    assert_eq!(
        r1.missed_unix_ms,
        Some(instant("2026-12-08T08:00:00Z").as_millisecond() as u64)
    );
}

#[test]
fn a_missed_reminder_expires_after_a_day() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "one off"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Daily, "daily"),
            &now,
        )
        .unwrap();
    let tz = TimeZone::UTC;
    let watched = instant("2026-12-05T18:01:00Z");
    assert_eq!(
        rig.reminders
            .tend(instant("2026-12-05T18:30:00Z"), &tz, watched)
            .missed,
        ["r1", "r2"]
    );

    // Missed a day ago. A one-off is removed; a repeat only loses its missed time.
    // Its next time has come due while watching, so it rings and is not missed again.
    let tended = rig.reminders.tend(
        instant("2026-12-06T18:31:00Z"),
        &tz,
        instant("2026-12-06T18:00:00Z"),
    );
    assert_eq!(tended.ring, ["r2"]);
    assert_eq!(tended.expired, ["r1", "r2"]);
    assert!(rig.reminders.get("r1").is_none());
    assert_eq!(rig.reminders.get("r2").unwrap().missed_unix_ms, None);
    assert_eq!(rig.reminders.missed_count(), 0);
}

#[test]
fn rang_heard_or_not_moves_a_reminder_on() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    let tz = TimeZone::UTC;
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "heard"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "not heard"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Daily, "daily"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Daily, "daily missed"),
            &now,
        )
        .unwrap();
    let ring_time = instant("2026-12-05T18:00:20Z");

    rig.reminders.rang("r1", true, ring_time, &tz);
    assert!(rig.reminders.get("r1").is_none());
    assert!(!rig.recording("r1").exists());

    rig.reminders.rang("r2", false, ring_time, &tz);
    let r2 = rig.reminders.get("r2").unwrap();
    assert_eq!(r2.at, civil("2026-12-05T18:00"));
    assert_eq!(
        r2.missed_unix_ms,
        Some(instant("2026-12-05T18:00:00Z").as_millisecond() as u64)
    );

    rig.reminders.rang("r3", true, ring_time, &tz);
    let r3 = rig.reminders.get("r3").unwrap();
    assert_eq!(
        (r3.at, r3.missed_unix_ms),
        (civil("2026-12-06T18:00"), None)
    );

    rig.reminders.rang("r4", false, ring_time, &tz);
    let r4 = rig.reminders.get("r4").unwrap();
    assert_eq!(
        (r4.at, r4.missed_unix_ms.is_some()),
        (civil("2026-12-06T18:00"), true)
    );

    // Unknown ids are ignored.
    rig.reminders.rang("r9", true, ring_time, &tz);
    assert_eq!(rig.reminders.all().len(), 3);
}

#[test]
fn spoken_removes_a_one_off_and_clears_a_repeat() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    let tz = TimeZone::UTC;
    let ring_time = instant("2026-12-05T18:30:00Z");
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "one off"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Daily, "daily"),
            &now,
        )
        .unwrap();
    rig.reminders.rang("r1", false, ring_time, &tz);
    rig.reminders.rang("r2", false, ring_time, &tz);

    rig.reminders.spoken("r1");
    rig.reminders.spoken("r2");
    assert!(rig.reminders.get("r1").is_none());
    assert!(!rig.recording("r1").exists());
    assert_eq!(rig.reminders.get("r2").unwrap().missed_unix_ms, None);
    assert_eq!(rig.reminders.missed_count(), 0);
}

#[test]
fn missed_words_go_to_the_person_and_everyone_or_to_all() {
    let rig = Rig::new();
    let anna = rig.person("Anna");
    let ben = rig.person("Ben");
    let now = utc("2026-12-05T17:00:00Z");
    let tz = TimeZone::UTC;
    let ring_time = instant("2026-12-05T18:30:00Z");
    rig.reminders
        .add(words(&anna, "2026-12-05T18:00", Repeat::Once, "anna"), &now)
        .unwrap();
    rig.reminders
        .add(words(&ben, "2026-12-05T18:10", Repeat::Once, "ben"), &now)
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T18:20", Repeat::Once, "everyone"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(alarm(&anna, "2026-12-05T18:05", Repeat::Once), &now)
        .unwrap();
    for id in ["r1", "r2", "r3", "r4"] {
        rig.reminders.rang(id, false, ring_time, &tz);
    }

    let texts =
        |list: Vec<Reminder>| -> Vec<String> { list.into_iter().filter_map(|r| r.text).collect() };
    assert_eq!(
        texts(rig.reminders.missed_to_speak(Some(anna.as_str()))),
        ["anna", "everyone"]
    );
    assert_eq!(
        texts(rig.reminders.missed_to_speak(None)),
        ["anna", "ben", "everyone"]
    );
    assert_eq!(texts(rig.reminders.missed_for_everyone()), ["everyone"]);
    // The alarm is missed but never spoken.
    assert_eq!(rig.reminders.missed_count(), 3);
}

#[test]
fn a_removed_person_is_invisible_and_pruned_on_the_next_save() {
    let rig = Rig::new();
    let anna = rig.person("Anna");
    let now = utc("2026-12-05T17:00:00Z");
    rig.reminders
        .add(words(&anna, "2026-12-05T18:00", Repeat::Once, "anna"), &now)
        .unwrap();
    rig.reminders
        .add(
            words(EVERYONE, "2026-12-05T19:00", Repeat::Once, "everyone"),
            &now,
        )
        .unwrap();
    assert!(rig.recording("r1").exists());

    rig.people.delete_person(&anna).unwrap();
    assert_eq!(
        rig.reminders
            .all()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["r2"]
    );
    assert!(
        rig.reminders
            .visible(Some(anna.as_str()))
            .iter()
            .all(|r| r.list == EVERYONE)
    );
    assert_eq!(
        rig.reminders
            .next_due(instant("2026-12-05T17:00:00Z"), &TimeZone::UTC)
            .unwrap()
            .1
            .id,
        "r2"
    );
    assert!(rig.reminders.get("r1").is_none());

    // The next save prunes the removed person's reminder and its recording.
    rig.reminders
        .add(alarm(EVERYONE, "2026-12-05T20:00", Repeat::Once), &now)
        .unwrap();
    assert!(!rig.recording("r1").exists());
    let reopened = open_reminders(rig.dir.path(), open_people(rig.dir.path()));
    assert_eq!(
        reopened
            .all()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["r2", "r3"]
    );
}

#[test]
fn cancel_visible_only_removes_what_the_request_sees() {
    let rig = Rig::new();
    let anna = rig.person("Anna");
    let ben = rig.person("Ben");
    let now = utc(UTC_MORNING);
    rig.reminders
        .add(words(&anna, "2026-12-05T18:00", Repeat::Once, "anna"), &now)
        .unwrap();
    assert_eq!(
        sentence(rig.reminders.cancel_visible("r1", Some(ben.as_str()))),
        "There is no reminder r1. list_reminders lists them."
    );
    let cancelled = rig
        .reminders
        .cancel_visible("r1", Some(anna.as_str()))
        .unwrap();
    assert_eq!(cancelled.text.as_deref(), Some("anna"));
    assert!(rig.reminders.all().is_empty());
}

#[test]
fn a_reminder_survives_a_reload_with_its_recording() {
    let rig = Rig::new();
    let anna = rig.person("Anna");
    let now = utc(UTC_MORNING);
    rig.reminders
        .add(
            words(&anna, "2026-12-05T18:00", Repeat::Once, "call the plumber"),
            &now,
        )
        .unwrap();
    rig.reminders
        .add(alarm(EVERYONE, "2026-12-05T07:00", Repeat::Weekdays), &now)
        .unwrap();
    let before = rig.reminders.all();

    let path = rig.dir.path().join("reminders.toml");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("at = \"2026-12-05T18:00\""), "{text}");
    assert!(text.contains("repeat = \"weekdays\""), "{text}");
    assert!(!text.contains("missed_unix_ms"), "{text}");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(rig.recording("r1")).unwrap(), vec![7; 10]);

    let reopened = open_reminders(rig.dir.path(), rig.people.clone());
    assert_eq!(reopened.all(), before);
    assert_eq!(reopened.audio_path("r1"), Some(rig.recording("r1")));
    assert_eq!(reopened.audio_path("r2"), None);
    // The ids carry on after a restart.
    let next = reopened
        .add(alarm(EVERYONE, "2026-12-05T08:00", Repeat::Once), &now)
        .unwrap();
    assert_eq!(next.id, "r3");
}

#[test]
fn an_unreadable_entry_is_kept_aside_and_the_rest_loads() {
    let rig = Rig::new();
    fs::write(
        rig.dir.path().join("reminders.toml"),
        "next_id = 5\n[[reminder]]\nid = \"r4\"\nlist = \"everyone\"\nat = \"2026-12-05T18:00\"\nrepeat = \"sometimes\"\nsource = \"voice\"\nsaved_unix_ms = 1\nrevision = 1\n[[reminder]]\nid = \"r2\"\nlist = \"everyone\"\nat = \"2026-12-05T18:00\"\nrepeat = \"once\"\nsource = \"voice\"\nsaved_unix_ms = 1\nrevision = 1\n",
    )
    .unwrap();
    let reopened = open_reminders(rig.dir.path(), rig.people.clone());
    assert_eq!(
        reopened
            .all()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["r2"]
    );
    let now = utc(UTC_MORNING);
    assert_eq!(
        reopened
            .add(alarm(EVERYONE, "2026-12-05T08:00", Repeat::Once), &now)
            .unwrap()
            .id,
        "r5"
    );
}

#[test]
fn a_recording_that_cannot_be_written_refuses_the_reminder() {
    let rig = Rig::new();
    // A file where the recordings' directory should be.
    fs::write(rig.dir.path().join("reminders"), b"in the way").unwrap();
    let now = utc(UTC_MORNING);
    let refused = rig
        .reminders
        .add(
            words(EVERYONE, "2026-12-05T18:00", Repeat::Once, "call"),
            &now,
        )
        .unwrap_err();
    assert_eq!(refused.reason, Reason::NotRecorded);
    assert!(
        refused
            .sentence
            .starts_with("Pinna couldn't save the recording:")
    );
    assert!(rig.reminders.all().is_empty());
}

#[test]
fn a_refusal_maps_to_its_refusal_kind() {
    let refused = |reason| Refused {
        reason,
        sentence: "s".into(),
    };
    assert_eq!(
        refused(Reason::Unknown).refusal(),
        Refusal::NotFound("s".into())
    );
    assert_eq!(
        refused(Reason::NoList).refusal(),
        Refusal::NotFound("s".into())
    );
    assert_eq!(
        refused(Reason::Changed).refusal(),
        Refusal::Conflict("s".into())
    );
    assert_eq!(
        refused(Reason::Full).refusal(),
        Refusal::Invalid("s".into())
    );
    assert_eq!(Reason::Changed.label(), "changed");
    assert_eq!(Reason::Unknown.label(), "unknown_reminder");
}

#[test]
fn describe_reads_back_a_reminder_and_an_alarm() {
    let reminder = Reminder {
        id: "r3".into(),
        list: "p1".into(),
        at: civil("2026-12-05T18:00"),
        repeat: Repeat::Once,
        text: Some("call the plumber".into()),
        audio: Some("r3.mp3".into()),
        source: Source::Voice,
        saved_unix_ms: 1,
        revision: 1,
        missed_unix_ms: None,
    };
    assert_eq!(
        describe(&reminder, "Anna"),
        "Reminder r3 for Anna, Saturday 5 December at 18:00: call the plumber."
    );
    let alarm = Reminder {
        id: "r4".into(),
        list: EVERYONE.into(),
        at: civil("2026-12-07T07:00"),
        repeat: Repeat::Weekdays,
        text: None,
        audio: None,
        ..reminder
    };
    assert_eq!(
        describe(&alarm, "everyone"),
        "Alarm r4 for everyone, on weekdays at 07:00, next Monday 7 December."
    );
}

#[test]
fn next_due_skips_a_missed_one_off() {
    let rig = Rig::new();
    let now = utc("2026-12-05T17:00:00Z");
    let tz = TimeZone::UTC;
    rig.reminders
        .add(alarm(EVERYONE, "2026-12-05T18:00", Repeat::Once), &now)
        .unwrap();
    rig.reminders
        .add(alarm(EVERYONE, "2026-12-05T19:00", Repeat::Once), &now)
        .unwrap();
    assert_eq!(
        rig.reminders
            .next_due(instant("2026-12-05T17:00:00Z"), &tz)
            .unwrap()
            .1
            .id,
        "r1"
    );
    rig.reminders
        .rang("r1", false, instant("2026-12-05T18:30:00Z"), &tz);
    assert_eq!(
        rig.reminders
            .next_due(instant("2026-12-05T18:30:00Z"), &tz)
            .unwrap()
            .1
            .id,
        "r2"
    );
    assert!(
        rig.reminders
            .next_due(instant("2026-12-05T19:00:00Z"), &tz)
            .is_none()
    );
}
