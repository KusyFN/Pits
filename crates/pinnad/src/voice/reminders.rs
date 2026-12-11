//! Reminders and alarms on the voice lane (ADR 0047): the ring when one
//! comes due, the queue of those that wait for the satellite to be free, and
//! the missed reminders said once someone is there. What comes due is decided
//! by [`crate::reminders::Reminders`]; this module plays it.
//!
//! Only standalone mode rings: with a time zone set and the clock synced. A
//! ring is not an alarm's own loop: a reminder plays its tone and words three
//! times, [`ROUND_GAP`] apart, and an alarm loops its tone as a timer's does.
//! The ring's end is the one place a reminder is told it was heard or missed
//! (`end_ring`). A reminder's words never reach a log line.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use pinna_assist::reply::{AudioBody, AudioKind, SpeechAudio};
use pinna_audio::{Speaker, tone};
use tokio::sync::mpsc;

use super::local::open_reply_item;
use super::{Brain, Input, Phase, PlaybackKind};
use crate::reminders::{Reminder, Reminders, Tended};
use crate::settings::Mode;

/// How many times a reminder with words rings: the tone, then its words.
const ROUNDS: u8 = 3;
/// From a round's words to the next round's tone.
const ROUND_GAP: Duration = Duration::from_secs(20);
/// An update's restart waits while a reminder comes due this soon.
const UPDATE_WAIT: i64 = 10 * 60;
/// The clock is asked at most this often while it isn't synced.
const SYNC_CHECK: Duration = Duration::from_secs(1);
/// Tend runs at most this often.
const TEND: Duration = Duration::from_secs(1);

/// What rings, besides a timer (see `Ringing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ring {
    /// A device timer's alarm (timers.rs). It is not a reminder.
    Timer,
    /// Alarms due together ring as one; all their ids, the first one first.
    Alarms(Vec<String>),
    /// A reminder in its `round` (1 to 3). `next` is when the next round's
    /// tone starts, once this round's words have been said.
    Reminder { round: u8, next: Option<Instant> },
}

/// The alarm that rings now: a timer, or the reminders and alarms of
/// [`Ring`]. `id` is the timer's id, or the first reminder's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ringing {
    pub(super) id: String,
    pub(super) since: Instant,
    pub(super) what: Ring,
}

impl Ringing {
    #[cfg(test)]
    pub(super) fn timer(id: &str, since: Instant) -> Self {
        Self {
            id: id.into(),
            since,
            what: Ring::Timer,
        }
    }

    /// The reminder ids this ring holds; none for a timer.
    fn reminder_ids(&self) -> Vec<String> {
        match &self.what {
            Ring::Timer => vec![],
            Ring::Alarms(ids) => ids.clone(),
            Ring::Reminder { .. } => vec![self.id.clone()],
        }
    }
}

/// How a ring ends. Only a reminder or alarm is told which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    /// A person or a command stopped it: the wake word, Action, Stop, a
    /// cancelled request, or a mode switch.
    Heard,
    /// It ran out by itself: the last round, or the alarm's timeout.
    Ended,
    /// Its time is gone, or the watch stopped. The store is not told.
    Gone,
}

/// What the Brain keeps for reminders between inputs. The store itself is
/// the Brain's `opts.reminders`.
#[derive(Debug)]
pub(super) struct State {
    /// Due and waiting for the satellite to be free, in due order.
    pub(super) queue: VecDeque<String>,
    /// Missed reminders with words, waiting to be said.
    pub(super) to_speak: VecDeque<String>,
    /// The missed reminder being said: its tone, then its words.
    pub(super) speaking: Option<String>,
    /// When watching began: reminders due before it are late, not due.
    pub(super) watched_since: Option<Timestamp>,
    /// The time zone that watching is for; a change starts watching again.
    watched_zone: Option<String>,
    /// Whether the clock has synced, once it has (ADR 0047).
    synced: bool,
    synced_checked: Option<Instant>,
    last_tend: Option<Instant>,
    /// Asked for the clock. Tests put their own answer here.
    pub(super) clock_synced: fn() -> bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            to_speak: VecDeque::new(),
            speaking: None,
            watched_since: None,
            watched_zone: None,
            synced: false,
            synced_checked: None,
            last_tend: None,
            clock_synced: crate::clock::synced,
        }
    }
}

impl State {
    /// Waiting for the satellite to be free: a reminder that comes due is
    /// rung, and no follow-up window opens after a reply (ADR 0047).
    pub(super) fn waiting(&self) -> bool {
        !self.queue.is_empty()
    }
}

impl Brain {
    fn reminder_store(&self) -> Option<Arc<Reminders>> {
        self.opts.reminders.clone()
    }

    /// The satellite's time zone, if one is set and not blank.
    fn reminder_zone(&self) -> Option<String> {
        self.settings
            .time_zone
            .as_deref()
            .map(str::trim)
            .filter(|zone| !zone.is_empty())
            .map(str::to_owned)
    }

    /// The zone the store works in. UTC until one is set, which never rings
    /// (the watch needs a zone).
    fn reminder_tz(&self) -> TimeZone {
        crate::clock::resolve(self.settings.time_zone.as_deref()).0
    }

    /// Whether the clock has synced. Asked at most once a second, and once
    /// true it is remembered (ADR 0047).
    fn clock_has_synced(&mut self, now: Instant) -> bool {
        if self.reminders.synced {
            return true;
        }
        if self
            .reminders
            .synced_checked
            .is_some_and(|at| now.duration_since(at) < SYNC_CHECK)
        {
            return false;
        }
        self.reminders.synced_checked = Some(now);
        self.reminders.synced = (self.reminders.clock_synced)();
        self.reminders.synced
    }

    /// Starts or keeps the watch. Watching needs standalone mode, a time zone
    /// and a synced clock. Returns whether reminders are watched now.
    fn watch_reminders(&mut self, now: Instant, wall: Timestamp) -> bool {
        let zone = self.reminder_zone();
        let watching =
            self.settings.mode == Mode::Standalone && zone.is_some() && self.clock_has_synced(now);
        if !watching {
            if self.reminders.watched_since.is_some() {
                self.stop_watching();
            }
            return false;
        }
        if self.reminders.watched_since.is_none() || self.reminders.watched_zone != zone {
            tracing::info!("reminders: watching the clock from now");
            self.reminders.watched_since = Some(wall);
            self.reminders.watched_zone = zone;
        }
        true
    }

    /// Watching stopped: the waiting queues are cleared, and the store is
    /// left alone. A ring in progress ends without being told.
    fn stop_watching(&mut self) {
        tracing::info!("reminders: no longer watching the clock");
        self.reminders.watched_since = None;
        self.reminders.watched_zone = None;
        self.reminders.queue.clear();
        self.reminders.to_speak.clear();
        if self
            .ringing
            .as_ref()
            .is_some_and(|r| !matches!(r.what, Ring::Timer))
        {
            self.end_ring(Ending::Gone);
        }
        if self.reminders.speaking.is_some() {
            self.stop_playback();
        }
    }

    /// After every tick: tend the store once a second, then ring or say what
    /// can be, as the satellite is free (ADR 0047). `now` is the Brain's
    /// clock, `wall` the wall clock; the store's times are on `wall`.
    pub(super) fn tend_reminders(&mut self, now: Instant, wall: Timestamp) {
        let Some(store) = self.reminder_store() else {
            return;
        };
        if !self.watch_reminders(now, wall) {
            return;
        }
        let tend_due = self
            .reminders
            .last_tend
            .is_none_or(|at| now.duration_since(at) >= TEND);
        if tend_due {
            self.reminders.last_tend = Some(now);
            let since = self.reminders.watched_since.unwrap_or(wall);
            let tz = self.reminder_tz();
            let tended = store.tend(wall, &tz, since);
            self.take_tended(tended);
        }
        self.prune_reminders(&store);
        self.next_round(now);
        if self.ringing.is_none() && self.free_for_a_reminder() {
            self.start_next_ring(now, &store);
        }
        self.say_next_missed(&store);
    }

    /// Counts what tend decided and queues the ids that came due.
    fn take_tended(&mut self, tended: Tended) {
        for _ in &tended.missed {
            self.shared.counters.reminder("missed");
        }
        for _ in tended.expired.iter().chain(&tended.dropped) {
            self.shared.counters.reminder("expired");
        }
        for id in tended.ring {
            let ringing = self
                .ringing
                .as_ref()
                .is_some_and(|r| r.reminder_ids().contains(&id));
            if ringing
                || self.reminders.queue.contains(&id)
                || self.reminders.speaking.as_ref() == Some(&id)
            {
                continue;
            }
            tracing::info!("reminder {id} is due");
            self.reminders.queue.push_back(id);
        }
    }

    /// A waiting or ringing reminder that was cancelled is dropped, and its
    /// ring ends without being told (ADR 0047).
    fn prune_reminders(&mut self, store: &Reminders) {
        self.reminders.queue.retain(|id| store.get(id).is_some());
        self.reminders.to_speak.retain(|id| store.get(id).is_some());
        if self
            .reminders
            .speaking
            .as_ref()
            .is_some_and(|id| store.get(id).is_none())
        {
            self.reminders.speaking = None;
            self.stop_playback();
        }
        let Some(ringing) = &mut self.ringing else {
            return;
        };
        if let Ring::Alarms(ids) = &mut ringing.what {
            ids.retain(|id| store.get(id).is_some());
            if ids.is_empty() {
                self.end_ring(Ending::Gone);
            }
        } else if matches!(ringing.what, Ring::Reminder { .. }) && store.get(&ringing.id).is_none()
        {
            self.end_ring(Ending::Gone);
        }
    }

    /// Nothing else may hold the voice lane: a reminder or alarm rings only
    /// then. The microphones may be off: it rings while muted (ADR 0047).
    fn free_for_a_reminder(&self) -> bool {
        self.phase == Phase::Idle
            && self.local.run.is_none()
            && self.ringing.is_none()
            && self.playback.is_none()
            && self.calibration.is_none()
            && !self.enrolling()
    }

    /// Starts the next round of a reminder that waits between rounds.
    fn next_round(&mut self, now: Instant) {
        let mut started = false;
        if let Some(Ringing {
            what: Ring::Reminder { round, next },
            ..
        }) = &mut self.ringing
            && next.is_some_and(|at| now >= at)
            && self.playback.is_none()
        {
            *round += 1;
            *next = None;
            started = true;
        }
        if started {
            self.play_tone();
        }
    }

    /// Rings the first waiting reminder, or every waiting alarm at once. A
    /// reminder whose time was cancelled is skipped.
    fn start_next_ring(&mut self, now: Instant, store: &Reminders) {
        while let Some(id) = self.reminders.queue.pop_front() {
            let Some(reminder) = store.get(&id) else {
                continue;
            };
            let what = if reminder.is_alarm() {
                let mut ids = vec![id.clone()];
                for other in std::mem::take(&mut self.reminders.queue) {
                    if store.get(&other).is_some_and(|r| r.is_alarm()) {
                        ids.push(other);
                    } else {
                        self.reminders.queue.push_back(other);
                    }
                }
                Ring::Alarms(ids)
            } else {
                Ring::Reminder {
                    round: 1,
                    next: None,
                }
            };
            tracing::info!("{} {id} rings", kind_word(&reminder));
            // The alarm comes first, as it does for a request (ADR 0050).
            self.dots_stop("a reminder or an alarm");
            self.ringing = Some(Ringing {
                id,
                since: now,
                what,
            });
            self.play_tone();
            return;
        }
    }

    /// Plays the alarm tone once as a reminder's round or a missed reminder's
    /// start, or as an alarm's loop (`PlaybackDone`).
    fn play_tone(&mut self) {
        self.play_pcm(
            tone::timer_alarm(self.settings.timer_alarm_sound().sound()),
            PlaybackKind::Alarm,
        );
    }

    /// The tone of a reminder or a missed reminder has sounded: its words
    /// play next. Returns false for the other rings, which loop their tone.
    pub(super) fn reminder_tone_done(&mut self) -> bool {
        let (id, ringing) = match (&self.ringing, &self.reminders.speaking) {
            (Some(r), _) if matches!(r.what, Ring::Reminder { .. }) => (r.id.clone(), true),
            (None, Some(id)) => (id.clone(), false),
            _ => return false,
        };
        let path = self
            .reminder_store()
            .and_then(|store| store.audio_path(&id));
        match path {
            Some(path) => self.play_recording(path),
            None => {
                // A damaged file: the tone alone, and the reminder is missed
                // (ADR 0047).
                tracing::warn!("reminder {id} has no recording to play");
                if ringing {
                    self.end_ring(Ending::Ended);
                } else {
                    self.reminders.speaking = None;
                }
            }
        }
        true
    }

    fn play_recording(&mut self, path: PathBuf) {
        let token = self.begin_playback(PlaybackKind::Reminder);
        let task = tokio::spawn(play_file(
            self.speaker.clone(),
            path,
            token,
            self.self_tx.clone(),
        ));
        self.playback = Some((token, PlaybackKind::Reminder, task));
    }

    /// The words of a reminder have sounded (`PlaybackKind::Reminder`). A
    /// ringing reminder waits for its next round, or ends after the last. A
    /// missed one said is done.
    pub(super) fn reminder_words_done(&mut self, ok: bool, now: Instant) {
        let more_rounds = match &mut self.ringing {
            Some(Ringing {
                what: Ring::Reminder { round, next },
                ..
            }) => {
                let more = *round < ROUNDS;
                if more {
                    *next = Some(now + ROUND_GAP);
                }
                Some(more)
            }
            _ => None,
        };
        match more_rounds {
            Some(true) => {}
            Some(false) => self.end_ring(Ending::Ended),
            None => {
                if let Some(id) = self.reminders.speaking.take() {
                    if ok {
                        self.shared.counters.reminder("spoken_late");
                        if let Some(store) = self.reminder_store() {
                            store.spoken(&id);
                        }
                        tracing::info!("missed reminder {id} said");
                    } else {
                        tracing::info!("missed reminder {id} couldn't be said; it stays missed");
                    }
                }
            }
        }
    }

    /// The one place a ring stops by a person or the satellite: its playback
    /// stops, and each reminder or alarm in it is told how it ended (ADR
    /// 0047).
    pub(super) fn end_ring(&mut self, ending: Ending) {
        let Some(ringing) = self.ringing.take() else {
            return;
        };
        self.stop_playback();
        let ids = ringing.reminder_ids();
        if ids.is_empty() || ending == Ending::Gone {
            return;
        }
        let Some(store) = self.reminder_store() else {
            return;
        };
        let heard = ending == Ending::Heard;
        let tz = self.reminder_tz();
        for id in ids {
            if store.get(&id).is_none() {
                continue;
            }
            tracing::info!(
                "{} {id} {}",
                "ring ends",
                if heard { "heard" } else { "missed" }
            );
            store.rang(&id, heard, Timestamp::now(), &tz);
            self.shared
                .counters
                .reminder(if heard { "heard" } else { "missed" });
        }
    }

    /// A timer came due while a reminder or alarm rings: the timer takes the
    /// voice lane. The reminder or alarm waits at the front of the queue, and
    /// is not told it was rung (ADR 0047).
    pub(super) fn reminders_yield_to_timer(&mut self) {
        let Some(ringing) = self.ringing.take() else {
            return;
        };
        if matches!(ringing.what, Ring::Timer) {
            return;
        }
        self.stop_playback();
        for id in ringing.reminder_ids().into_iter().rev() {
            tracing::info!("reminder {id} waits for the timer to finish");
            self.reminders.queue.push_front(id);
        }
    }

    /// Something stopped the playback of a missed reminder: a wake word, or
    /// anything else that takes the voice lane. It stays missed.
    pub(super) fn reminder_cut(&mut self) {
        if let Some(id) = self.reminders.speaking.take() {
            tracing::info!("missed reminder {id} stopped; it stays missed");
        }
    }

    /// A wake word stops a missed reminder being said; it stays missed (the
    /// word starts a request, which is what the satellite is for).
    pub(super) fn wake_stops_missed(&mut self) {
        if self.reminders.speaking.is_some() {
            self.stop_playback();
        }
    }

    /// The Action button while a missed reminder is said: it stops, and
    /// counts as said.
    pub(super) fn reminder_said_by_action(&mut self) {
        let Some(id) = self.reminders.speaking.take() else {
            return;
        };
        tracing::info!("missed reminder {id} stopped by Action; said");
        self.stop_playback();
        self.shared.counters.reminder("spoken_late");
        if let Some(store) = self.reminder_store() {
            store.spoken(&id);
        }
    }

    /// Queues the missed reminders a person's request can say: that
    /// person's and everyone's, or everyone's without a person (ADR 0047).
    /// Called when a spoken request or follow-up ends.
    pub(super) fn queue_missed_after_run(&mut self, person: Option<&str>) {
        if self.settings.mode != Mode::Standalone {
            return;
        }
        let Some(store) = self.reminder_store() else {
            return;
        };
        let missed = match person {
            Some(_) => store.missed_to_speak(person),
            None => store.missed_for_everyone(),
        };
        self.queue_missed(missed);
    }

    /// The Action button with missed reminders: all of them are queued to be
    /// said, once [`Brain::press_says_missed`] found some.
    pub(super) fn queue_missed_for_action(&mut self) {
        if self.settings.mode != Mode::Standalone {
            return;
        }
        let Some(store) = self.reminder_store() else {
            return;
        };
        let missed = store.missed_to_speak(None);
        self.queue_missed(missed);
    }

    /// A press of Action says the missed reminders: some wait to be said,
    /// and the microphones are on, since a muted satellite says none
    /// (ADR 0047).
    pub(super) fn press_says_missed(&self) -> bool {
        !self.muted()
            && self.settings.mode == Mode::Standalone
            && self
                .reminder_store()
                .is_some_and(|store| !store.missed_to_speak(None).is_empty())
    }

    fn queue_missed(&mut self, missed: Vec<Reminder>) {
        for reminder in missed {
            if !self.reminders.to_speak.contains(&reminder.id) {
                tracing::info!("missed reminder {} waits to be said", reminder.id);
                self.reminders.to_speak.push_back(reminder.id);
            }
        }
    }

    /// Says the next queued missed reminder when the satellite is free and
    /// the microphones are on (ADR 0047). Its tone plays first, then its
    /// words, once.
    fn say_next_missed(&mut self, store: &Reminders) {
        if self.reminders.speaking.is_some()
            || self.reminders.to_speak.is_empty()
            || !self.free_for_a_reminder()
            || self.muted()
        {
            return;
        }
        while let Some(id) = self.reminders.to_speak.pop_front() {
            if store.get(&id).is_none() {
                continue;
            }
            tracing::info!("saying missed reminder {id}");
            self.reminders.speaking = Some(id);
            self.play_tone();
            return;
        }
    }

    /// Whether an update's restart waits: a reminder rings, waits, is said
    /// or comes due within [`UPDATE_WAIT`] (ADR 0047, amending ADR 0017).
    pub(super) fn reminders_hold_update(&self) -> bool {
        if self.reminders.watched_since.is_none() {
            return false;
        }
        let ringing = self
            .ringing
            .as_ref()
            .is_some_and(|r| !matches!(r.what, Ring::Timer));
        if ringing || self.reminders.waiting() || !self.reminders.to_speak.is_empty() {
            return true;
        }
        if self.reminders.speaking.is_some() {
            return true;
        }
        let Some(store) = self.reminder_store() else {
            return false;
        };
        let now = Timestamp::now();
        store
            .next_due(now, &self.reminder_tz())
            .is_some_and(|(at, _)| at.as_second() - now.as_second() <= UPDATE_WAIT)
    }

    /// Whether the notification effect shows for missed reminders with words
    /// (ADR 0047): standalone mode and some are missed.
    pub(super) fn reminders_missed_showing(&self) -> bool {
        self.settings.mode == Mode::Standalone
            && self
                .reminder_store()
                .is_some_and(|store| store.missed_count() > 0)
    }
}

fn kind_word(reminder: &Reminder) -> &'static str {
    if reminder.is_alarm() {
        "alarm"
    } else {
        "reminder"
    }
}

/// Plays a recording on the voice lane and reports [`Input::PlaybackDone`].
async fn play_file(
    speaker: Option<Arc<Speaker>>,
    path: PathBuf,
    token: u64,
    tx: mpsc::Sender<Input>,
) {
    let ok = match speaker {
        Some(speaker) => {
            let audio = SpeechAudio {
                kind: AudioKind::Sentence,
                mime: None,
                body: AudioBody::File(path),
            };
            match open_reply_item(&speaker, audio).await {
                Ok(playback) => matches!(playback.done.await, Ok(Ok(()))),
                Err(e) => {
                    tracing::warn!("reminder recording: {e}");
                    false
                }
            }
        }
        None => false,
    };
    let _ = tx.send(Input::PlaybackDone { token, ok }).await;
}

#[cfg(test)]
mod tests {
    use jiff::civil::DateTime;
    use pinna_audio::{Backend, SpeakerConfig};
    use pinna_esphome::EsphomeHandle;
    use pinna_hal::buttons::{Button, ButtonEvent};
    use tokio::sync::{mpsc, watch};

    use super::super::RING_TIMEOUT;
    use super::*;
    use crate::leds::LedState;
    use crate::people::People;
    use crate::people::notes::{EVERYONE, Source};
    use crate::reminders::{NewReminder, Repeat};
    use crate::settings::Settings;
    use crate::standalone::AssistLive;
    use crate::voice::{
        ApiCommand, ApiReply, Defaults, LocalOptions, NoopSpawner, Options, Shared, Snapshot,
    };

    /// 16-bit mono 16 kHz WAV of 50 ms, as a recording.
    fn recording() -> Vec<u8> {
        let samples = 50 * 16;
        let data_len = (samples * 2) as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        for v in [1u16, 1] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [16_000u32, 32_000] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [2u16, 16] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend((0..samples).flat_map(|_| 1_000i16.to_le_bytes()));
        bytes
    }

    fn always_synced() -> bool {
        true
    }

    /// A standalone satellite in UTC with a speaker and reminders in a temp
    /// directory. Its clock is `base` (instants) and the wall clock `wall`.
    struct Device {
        brain: Brain,
        /// What the Brain sends itself: playback reports.
        inputs: mpsc::Receiver<Input>,
        store: Arc<Reminders>,
        people: Arc<People>,
        _live: watch::Sender<Arc<AssistLive>>,
        _dir: tempfile::TempDir,
    }

    impl Device {
        fn new(mode: Mode) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (esp, _events) = EsphomeHandle::detached(256);
            let speaker = Arc::new(Speaker::new(SpeakerConfig::new(Backend::WavFile(
                dir.path().join("output.wav"),
            ))));
            let (self_tx, inputs) = mpsc::channel(64);
            let (live_tx, live) = watch::channel(Arc::new(AssistLive::empty()));
            let people = People::open(
                &crate::people::Paths::beside(&dir.path().join("settings.toml")),
                PathBuf::new(),
            );
            let store = Arc::new(Reminders::open(
                &dir.path().join("reminders.toml"),
                &dir.path().join("reminders"),
                people.clone(),
            ));
            let mut brain = Brain::new_with_local(
                esp,
                Some(speaker),
                Arc::new(Shared::default()),
                watch::channel(LedState::default()).0,
                watch::channel(Snapshot::default()).0,
                self_tx,
                Options {
                    key_file: dir.path().join("key"),
                    settings_file: dir.path().join("settings.toml"),
                    wake_words: crate::wakewords::test_catalogue(),
                    active_wake_words: vec!["alexa_v0.1".into()],
                    keywords: None,
                    defaults: Defaults {
                        node_name: "pinna-hall".into(),
                        friendly_name: "Hall".into(),
                        default_name: false,
                        wake_sound: false,
                        update_channel: crate::updates::UpdateChannel::Off,
                    },
                    updates: None,
                    mdns: None,
                    encrypted: false,
                    has_hw_privacy: false,
                    privacy_trigger: Vec::new(),
                    mute_lamp: None,
                    airplay: false,
                    bluetooth: false,
                    sendspin: None,
                    reminders: Some(store.clone()),
                    settings: Settings {
                        mode,
                        time_zone: Some("UTC".into()),
                        ..Settings::default()
                    },
                },
                LocalOptions {
                    live,
                    spawner: Arc::new(NoopSpawner),
                    timers_file: dir.path().join("timers.toml"),
                },
            );
            brain.boot_done = true;
            brain.reminders.clock_synced = always_synced;
            Self {
                brain,
                inputs,
                store,
                people,
                _live: live_tx,
                _dir: dir,
            }
        }

        /// The wall clock: `secs` after the moment of the test, in UTC.
        fn wall(secs: i64) -> Timestamp {
            Timestamp::now() + jiff::SignedDuration::from_secs(secs)
        }

        /// The Brain's clock `secs` from now. The rounds are timed from the
        /// real clock, so the tests time them from it too.
        fn at(&self, secs: u64) -> Instant {
            Instant::now() + Duration::from_secs(secs)
        }

        /// A civil time on the wall clock, `secs` after now (minute precision).
        fn civil(secs: i64) -> DateTime {
            let t = Self::wall(secs).to_zoned(TimeZone::UTC).datetime();
            t.date().at(t.hour(), t.minute(), 0, 0)
        }

        /// The instant a civil time is due, in UTC.
        fn due(at: DateTime) -> Timestamp {
            at.to_zoned(TimeZone::UTC).unwrap().timestamp()
        }

        /// A reminder with words, or an alarm, due at `at`.
        fn set(&self, at: DateTime, repeat: Repeat, words: Option<&str>) -> String {
            let now = Timestamp::now().to_zoned(TimeZone::UTC);
            let reminder = self
                .store
                .add(
                    NewReminder {
                        list: EVERYONE.into(),
                        at,
                        repeat,
                        text: words.map(str::to_owned),
                        audio: words.map(|_| recording()),
                        source: Source::Voice,
                    },
                    &now,
                )
                .unwrap();
            reminder.id
        }

        fn tend(&mut self, at: u64, wall: Timestamp) {
            let now = self.at(at);
            self.brain.tend_reminders(now, wall);
        }

        async fn api(&mut self, cmd: impl FnOnce(ApiReply) -> ApiCommand) -> Snapshot {
            let (reply, result) = tokio::sync::oneshot::channel();
            self.brain.handle(Input::Api(cmd(reply))).await;
            result.await.unwrap().unwrap()
        }

        async fn press(&mut self, button: Button) {
            self.brain
                .handle(Input::Button(ButtonEvent::Press(button)))
                .await;
        }

        async fn mute(&mut self, on: bool) {
            self.api(|r| ApiCommand::SetMute(on, r)).await;
        }

        /// Hand the Brain its own reports until one playback is done.
        async fn play_out(&mut self) {
            loop {
                let input = tokio::time::timeout(Duration::from_secs(5), self.inputs.recv())
                    .await
                    .expect("the playback reported in time")
                    .expect("the Brain's sender is alive");
                let done = matches!(input, Input::PlaybackDone { .. });
                self.brain.handle(input).await;
                if done {
                    return;
                }
            }
        }

        fn ringing_id(&self) -> Option<String> {
            self.brain.ringing.as_ref().map(|r| r.id.clone())
        }

        fn round(&self) -> Option<u8> {
            match self.brain.ringing.as_ref()?.what {
                Ring::Reminder { round, .. } => Some(round),
                _ => None,
            }
        }

        fn missed(&self, id: &str) -> bool {
            self.store
                .get(id)
                .is_some_and(|r| r.missed_unix_ms.is_some())
        }
    }

    /// Watching starts a second before `at`, so the reminder is due in it.
    fn start_watching(d: &mut Device, at: DateTime) {
        let due = Device::due(at);
        d.tend(0, due - jiff::SignedDuration::from_secs(60));
    }

    #[tokio::test]
    async fn a_due_reminder_rings_three_rounds_then_is_missed() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        start_watching(&mut d, at);
        let due = Device::due(at);

        d.tend(1, due);
        assert_eq!(d.ringing_id().as_deref(), Some(id.as_str()));
        assert_eq!(d.round(), Some(1));
        for round in 1..=ROUNDS {
            assert_eq!(d.round(), Some(round));
            // The tone, then the words.
            assert!(matches!(
                d.brain.playback,
                Some((_, PlaybackKind::Alarm, _))
            ));
            d.play_out().await;
            assert!(matches!(
                d.brain.playback,
                Some((_, PlaybackKind::Reminder, _))
            ));
            d.play_out().await;
            if round < ROUNDS {
                assert!(d.brain.playback.is_none());
                // The next round waits 20 seconds after the words.
                d.tend(0, due);
                assert_eq!(d.round(), Some(round));
                d.tend(ROUND_GAP.as_secs() + 1, due);
            }
        }
        assert!(d.brain.ringing.is_none());
        assert!(d.missed(&id), "nobody stopped it: it is missed");
    }

    #[tokio::test]
    async fn a_due_alarm_loops_until_the_timeout_then_is_missed() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, None);
        start_watching(&mut d, at);

        d.tend(1, Device::due(at));
        assert_eq!(d.ringing_id().as_deref(), Some(id.as_str()));
        d.play_out().await;
        assert!(
            matches!(d.brain.playback, Some((_, PlaybackKind::Alarm, _))),
            "the tone loops"
        );
        d.brain.ringing.as_mut().unwrap().since = Instant::now() - RING_TIMEOUT;
        d.play_out().await;
        assert!(d.brain.ringing.is_none());
        assert!(d.missed(&id));
    }

    #[tokio::test]
    async fn the_wake_word_stops_a_ringing_reminder_and_it_is_heard() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        start_watching(&mut d, at);
        d.tend(1, Device::due(at));
        assert!(d.brain.ringing.is_some());

        d.brain
            .handle(Input::Wake {
                id: "alexa_v0.1".into(),
                score: 0.9,
                level: -30.0,
            })
            .await;
        assert!(d.brain.ringing.is_none());
        assert!(d.store.get(&id).is_none(), "a one-off heard is removed");
    }

    #[tokio::test]
    async fn action_and_stop_stop_a_ringing_reminder_as_heard() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let first = d.set(at, Repeat::Once, Some("first"));
        start_watching(&mut d, at);
        d.tend(1, Device::due(at));
        d.press(Button::Action).await;
        assert!(d.brain.ringing.is_none());
        assert!(d.store.get(&first).is_none());

        let second = d.set(at, Repeat::Once, Some("second"));
        d.tend(2, Device::due(at));
        assert_eq!(d.ringing_id().as_deref(), Some(second.as_str()));
        d.api(ApiCommand::StopConversation).await;
        assert!(d.brain.ringing.is_none());
        assert!(d.store.get(&second).is_none());
    }

    #[tokio::test]
    async fn a_reminder_rings_while_muted() {
        let mut d = Device::new(Mode::Standalone);
        d.mute(true).await;
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        start_watching(&mut d, at);
        d.tend(1, Device::due(at));
        assert_eq!(d.ringing_id().as_deref(), Some(id.as_str()));
    }

    #[tokio::test]
    async fn nothing_rings_in_home_assistant_mode() {
        let mut d = Device::new(Mode::HomeAssistant);
        let at = Device::civil(120);
        d.set(at, Repeat::Once, Some("call the plumber"));
        d.tend(1, Device::due(at));
        assert!(d.brain.ringing.is_none());
        assert!(d.brain.playback.is_none());
    }

    #[tokio::test]
    async fn a_timer_finishing_during_a_reminder_takes_over_and_the_reminder_waits() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        start_watching(&mut d, at);
        d.tend(1, Device::due(at));
        assert_eq!(d.ringing_id().as_deref(), Some(id.as_str()));

        // The timer's alarm rings in its place: the reminder waits at the
        // front of the queue, and it was not rung, so it isn't missed.
        d.brain.timer_finished("t1".into()).await;
        assert!(matches!(
            d.brain.ringing.as_ref().map(|r| &r.what),
            Some(Ring::Timer)
        ));
        assert_eq!(d.brain.reminders.queue.front(), Some(&id));
        assert!(!d.missed(&id));

        // The timer's alarm ends by itself; the reminder rings from round 1.
        d.brain.ringing.as_mut().unwrap().since = Instant::now() - RING_TIMEOUT;
        d.play_out().await;
        assert!(d.brain.ringing.is_none());
        d.tend(2, Device::due(at));
        assert_eq!(d.ringing_id().as_deref(), Some(id.as_str()));
        assert_eq!(d.round(), Some(1));
    }

    #[tokio::test]
    async fn a_cancelled_reminder_stops_without_being_rung() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        start_watching(&mut d, at);
        d.tend(1, Device::due(at));
        assert!(d.brain.ringing.is_some());

        d.store.delete(&id).unwrap();
        d.tend(2, Device::due(at));
        assert!(d.brain.ringing.is_none());
        assert!(d.brain.playback.is_none());
        assert!(d.store.get(&id).is_none());
    }

    #[tokio::test]
    async fn the_update_restart_waits_for_a_reminder_due_within_ten_minutes() {
        let mut d = Device::new(Mode::Standalone);
        let soon = Device::civil(5 * 60);
        d.set(soon, Repeat::Once, Some("soon"));
        d.tend(0, Device::wall(0));
        assert!(d.brain.reminders_hold_update());

        let later = Device::civil(30 * 60);
        let mut d = Device::new(Mode::Standalone);
        d.set(later, Repeat::Once, Some("later"));
        d.tend(0, Device::wall(0));
        assert!(!d.brain.reminders_hold_update());
    }

    #[tokio::test]
    async fn a_missed_reminder_is_said_once_on_action_and_the_second_press_clears_the_notification()
    {
        let mut d = Device::new(Mode::Standalone);
        let anna = d
            .people
            .set_person(crate::people::PersonEdit {
                id: None,
                revision: 0,
                name: "Anna".into(),
                instructions: String::new(),
            })
            .unwrap()
            .id;
        let _ = anna;
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        // Watching starts after the time: it is late, and so missed.
        d.tend(
            0,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        assert!(d.missed(&id));
        assert_eq!(d.store.missed_count(), 1);

        d.brain.settings.notification = true;
        d.press(Button::Action).await;
        assert!(d.brain.settings.notification, "the first press speaks");
        d.tend(
            1,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        assert!(matches!(
            d.brain.playback,
            Some((_, PlaybackKind::Alarm, _))
        ));
        d.play_out().await;
        d.play_out().await;
        assert!(d.store.get(&id).is_none(), "said once, and removed");

        d.press(Button::Action).await;
        assert!(!d.brain.settings.notification, "the second press clears it");
    }

    #[tokio::test]
    async fn action_while_a_missed_reminder_is_said_counts_it_as_said() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        d.tend(
            0,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        assert!(d.missed(&id));

        d.press(Button::Action).await;
        d.tend(
            1,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        assert!(d.brain.reminders.speaking.is_some());
        d.press(Button::Action).await;
        assert!(d.brain.reminders.speaking.is_none());
        assert!(d.store.get(&id).is_none());
    }

    #[tokio::test]
    async fn a_press_while_muted_leaves_the_missed_reminders_for_later() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let late = Device::due(at) + jiff::SignedDuration::from_secs(10 * 60);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        d.tend(0, late);
        assert!(d.missed(&id));

        d.brain.sw_muted = true;
        d.press(Button::Action).await;
        assert!(
            d.brain.reminders.to_speak.is_empty(),
            "a muted press says none"
        );
        assert!(d.missed(&id));
        // The press runs its action, which refuses with the error tone.
        d.play_out().await;

        d.brain.sw_muted = false;
        d.press(Button::Action).await;
        d.tend(1, late);
        assert!(d.brain.reminders.speaking.is_some());
    }

    #[tokio::test]
    async fn a_wake_word_stops_a_missed_reminder_and_it_stays_missed() {
        let mut d = Device::new(Mode::Standalone);
        let at = Device::civil(120);
        let id = d.set(at, Repeat::Once, Some("call the plumber"));
        d.tend(
            0,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        d.press(Button::Action).await;
        d.tend(
            1,
            Device::due(at) + jiff::SignedDuration::from_secs(10 * 60),
        );
        assert!(d.brain.reminders.speaking.is_some());

        d.brain
            .handle(Input::Wake {
                id: "alexa_v0.1".into(),
                score: 0.9,
                level: -30.0,
            })
            .await;
        assert!(d.brain.reminders.speaking.is_none());
        assert!(d.missed(&id));
    }
}
