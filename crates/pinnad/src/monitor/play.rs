//! Playing another member's room on this satellite (ADR 0046): the stream
//! from the member, its audio on the speaker's live lane, and what the
//! listener says about the link.
//!
//! [`Player`] is the handle. The RPCs start and stop the room with it, and
//! the `baby_monitor` tool will too. Only one room plays at a time. A start
//! makes its first attempt itself, so a refusal reaches the caller and saves
//! nothing. The room is saved in `standalone.toml` with the group, so a
//! restart plays it again. [`drive`](Player::drive) is the one task that
//! reads the stream and feeds the [`Machine`](super::listener::Machine),
//! which decides what happens to the link.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use pinna_api::BabyMonitorMode;
use pinna_api::peer_monitor_message::Event;
use pinna_api::{PeerMonitorEndReason, PeerMonitorMessage};
use pinna_audio::live::LiveHandle;
use std::time::Instant;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::interval;

use super::listener::{Action, Begin, End, Input, Machine};
use super::phrases::Phrase;
use super::{BabyMonitor, Link, Playing, tap::Mode};
use crate::call::Calls;
use crate::group::Group;
use crate::group::client::{Broke, Failed, Monitor, To};
use crate::group::model::same_mac;
use crate::group::persisted::Room;
use crate::standalone::service::Refusal;
use crate::standalone::service::group::OFF_HERE;
use crate::voice::Input as BrainInput;

/// The alarm's tone volume: a floor, so it sounds at a low setting too
/// (ADR 0046). A placeholder, to be measured on the device.
pub const ALARM_FLOOR: u8 = 60;

/// How often the listener looks at the satellite's group and the link.
const TICK: Duration = Duration::from_secs(1);

const NOT_STANDALONE: &str =
    "This satellite is in Home Assistant mode. A baby monitor needs standalone mode.";
const NO_GROUP: &str = "This satellite is in no group. Add it to a group first.";
const OWN_ROOM: &str =
    "This satellite can't play its own room. Choose another satellite of its group.";
const NOT_A_MEMBER: &str = "That satellite isn't in this one's group.";
const NO_SPEAKER: &str = "This satellite has no speaker to play a room on.";
const VOLUME_ZERO: &str = "Turn the volume up first. At volume 0 you can't hear the room.";
/// A call has the live lane (ADR 0037).
const IN_A_CALL: &str = "In a call. Hang up first, then play the room.";

/// The speaker's live lane, as the listener drives it (ADR 0046). The
/// satellite's [`LiveHandle`] is one; a test records what reaches it.
pub trait Lane: Send + Sync {
    fn open(&self);
    fn push(&self, samples: Vec<i16>);
    fn reset(&self);
    fn close(&self);
}

impl Lane for LiveHandle {
    fn open(&self) {
        LiveHandle::open(self);
    }

    fn push(&self, samples: Vec<i16>) {
        LiveHandle::push(self, samples);
    }

    fn reset(&self) {
        LiveHandle::reset(self);
    }

    fn close(&self) {
        LiveHandle::close(self);
    }
}

/// What the listener asks the Brain to do, as [`Input::Monitor`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Say the sentence, when text-to-speech is ready.
    Say(Phrase),
    /// Sound the alarm tone, at its floor volume.
    Alarm,
}

/// A room this satellite plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The member's MAC, in lowercase colon form.
    pub mac: String,
    /// The member's name in the group's list.
    pub name: String,
    pub mode: Mode,
}

/// The run that plays the room now, and how to stop it.
struct Current {
    run: u64,
    mac: String,
    name: String,
    stop: oneshot::Sender<()>,
}

struct Inner {
    group: Arc<Group>,
    monitor: Arc<BabyMonitor>,
    /// The speaker's live lane, or `None` on a computer with no speaker.
    live: Option<Arc<dyn Lane>>,
    brain: mpsc::Sender<BrainInput>,
    /// The room playing now. Only its run may play audio or save the room.
    current: Mutex<Option<Current>>,
    /// Counts the runs, so a run is told apart from the ones before it.
    runs: AtomicU64,
    /// One start at a time, so two starts can't both save their room.
    starting: AsyncMutex<()>,
    /// Calls between members, which take the live lane while they run
    /// (ADR 0037). Set once main has built them.
    calls: OnceLock<Arc<Calls>>,
}

/// The room this satellite plays. Cheap to clone.
#[derive(Clone)]
pub struct Player {
    inner: Arc<Inner>,
}

impl Player {
    /// The listener of `group`'s baby monitors, which plays on `live` (the
    /// speaker's live lane, if there is a speaker) and says what it says to
    /// the Brain's queue `brain`.
    pub fn new(
        group: Arc<Group>,
        monitor: Arc<BabyMonitor>,
        live: Option<Arc<dyn Lane>>,
        brain: mpsc::Sender<BrainInput>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                group,
                monitor,
                live,
                brain,
                current: Mutex::new(None),
                runs: AtomicU64::new(0),
                starting: AsyncMutex::new(()),
                calls: OnceLock::new(),
            }),
        }
    }

    /// Refuse to play a room while a call runs (ADR 0037).
    pub fn set_calls(&self, calls: Arc<Calls>) {
        let _ = self.inner.calls.set(calls);
    }

    /// The MAC and the name of the room that plays now, if one does.
    pub fn playing(&self) -> Option<(String, String)> {
        self.inner
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| (c.mac.clone(), c.name.clone()))
    }

    /// Start playing the room of the member `mac` in `mode` (ADR 0046). The
    /// first attempt is made here: a refusal, or a member that doesn't
    /// answer, is the error, and nothing is saved. The room that played
    /// stops quietly, and the listener says which one replaced it.
    pub async fn start(&self, mac: &str, mode: Mode) -> Result<(), Refusal> {
        let _starting = self.inner.starting.lock().await;
        let group = &self.inner.group;
        let standalone = group.status().mode == crate::settings::Mode::Standalone;
        let volume = group.status().volume;
        if !standalone {
            return Err(refuse(NOT_STANDALONE));
        }
        if self.inner.calls.get().is_some_and(|calls| calls.is_busy()) {
            return Err(refuse(IN_A_CALL));
        }
        let saved = group.service().group();
        if !saved.on {
            return Err(refuse(OFF_HERE));
        }
        let Some(joined) = saved.joined else {
            return Err(refuse(NO_GROUP));
        };
        if same_mac(mac, group.own_mac()) {
            return Err(refuse(OWN_ROOM));
        }
        let Some((member, _)) = group
            .other_members()
            .into_iter()
            .find(|(m, _)| same_mac(&m.mac, mac))
        else {
            return Err(refuse(NOT_A_MEMBER));
        };
        if self.inner.live.is_none() {
            return Err(refuse(NO_SPEAKER));
        }
        if volume == 0 {
            return Err(refuse(VOLUME_ZERO));
        }
        let seen = group.seen();
        let Some(found) = seen
            .by_mac(&member.mac)
            .filter(|f| !f.ipv4.is_empty() || !f.ipv6.is_empty())
        else {
            return Err(refuse(format!(
                "The search doesn't list {} now. Check that it is on and on the same network, then try again.",
                member.name
            )));
        };
        let (monitor, _) = group
            .monitor(
                &To::heard(found),
                &joined,
                &member.mac,
                proto_mode(mode),
                group.limits().call,
            )
            .await
            .map_err(|failed| refuse(failure(&member.name, failed)))?;
        group
            .service()
            .set_room(Some(Room {
                mac: member.mac.clone(),
                mode,
            }))
            .await?;
        let target = Target {
            mac: member.mac.clone(),
            name: member.name.clone(),
            mode,
        };
        let (stop, stopped) = oneshot::channel();
        let run = self.inner.runs.fetch_add(1, Ordering::Relaxed);
        let previous = self.inner.current.lock().unwrap().replace(Current {
            run,
            mac: target.mac.clone(),
            name: target.name.clone(),
            stop,
        });
        let begin = match previous {
            Some(old) => {
                let _ = old.stop.send(());
                self.inner.release(false).await;
                tracing::info!(
                    "baby monitor: playing {} instead of {}",
                    target.name,
                    old.name
                );
                self.say(Phrase::Instead {
                    new: target.name.clone(),
                    old: old.name,
                })
                .await;
                Begin::Replacing
            }
            None => {
                tracing::info!("baby monitor: playing {} ({:?})", target.name, mode);
                Begin::Fresh
            }
        };
        self.spawn(run, target, begin, Some(monitor), stopped);
        Ok(())
    }

    /// Stop the room that plays, and forget it. Quiet: nothing is said. It
    /// succeeds when nothing plays.
    pub async fn stop(&self) {
        let Some(current) = self.inner.current.lock().unwrap().take() else {
            return;
        };
        let _ = current.stop.send(());
        self.inner.release(true).await;
        tracing::info!("baby monitor: stopped playing {}", current.name);
    }

    /// pinnad started with a room saved (ADR 0046): play it again, without a
    /// first attempt. The listener says "Playing ... again" once it works,
    /// and the alarm sounds if it doesn't work within 20 s.
    pub async fn resume(&self) {
        let Some(room) = self.inner.group.service().group().room else {
            return;
        };
        let target = Target {
            name: self.inner.group.member_name(&room.mac),
            mac: room.mac,
            mode: room.mode,
        };
        tracing::info!(
            "baby monitor: playing {} again after a restart",
            target.name
        );
        let (stop, stopped) = oneshot::channel();
        let run = self.inner.runs.fetch_add(1, Ordering::Relaxed);
        *self.inner.current.lock().unwrap() = Some(Current {
            run,
            mac: target.mac.clone(),
            name: target.name.clone(),
            stop,
        });
        self.spawn(run, target, Begin::Resume, None, stopped);
    }

    fn spawn(
        &self,
        run: u64,
        target: Target,
        begin: Begin,
        first: Option<Monitor>,
        stopped: oneshot::Receiver<()>,
    ) {
        let player = self.clone();
        tokio::spawn(async move { player.drive(run, target, begin, first, stopped).await });
    }

    async fn say(&self, phrase: Phrase) {
        let _ = self
            .inner
            .brain
            .send(BrainInput::Monitor(Note::Say(phrase)))
            .await;
    }

    /// Whether `run` is the room that plays now.
    fn owns(&self, run: u64) -> bool {
        self.inner
            .current
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.run == run)
    }

    /// The run ends quietly and forgets the room, if it still plays.
    async fn end_quietly(&self, run: u64, why: &str) {
        let taken = {
            let mut current = self.inner.current.lock().unwrap();
            match current.as_ref() {
                Some(c) if c.run == run => current.take(),
                _ => None,
            }
        };
        if let Some(current) = taken {
            self.inner.release(true).await;
            tracing::info!("baby monitor: stopped playing {}: {why}", current.name);
        }
    }

    /// Whether the satellite's group still has this room: the group is on,
    /// this satellite is in it, the room is saved, and it is standalone.
    fn keeps(&self, target: &Target) -> Option<&'static str> {
        let group = &self.inner.group;
        let saved = group.service().group();
        if !saved.on {
            return Some("satellite group is off");
        }
        if saved.joined.is_none() {
            return Some("this satellite left its group");
        }
        if group.status().mode != crate::settings::Mode::Standalone {
            return Some("this satellite left standalone mode");
        }
        if !saved.room.is_some_and(|r| same_mac(&r.mac, &target.mac)) {
            return Some("the room is no longer saved");
        }
        None
    }

    /// Open the room's stream again: the group's call, which returns once it
    /// has started. The reason is for the log.
    async fn connect(&self, target: &Target) -> Result<Monitor, String> {
        let group = &self.inner.group;
        let Some(joined) = group.service().group().joined else {
            return Err("this satellite is in no group".into());
        };
        let seen = group.seen();
        let Some(found) = seen
            .by_mac(&target.mac)
            .filter(|f| !f.ipv4.is_empty() || !f.ipv6.is_empty())
        else {
            return Err("the search doesn't list it".into());
        };
        group
            .monitor(
                &To::heard(found),
                &joined,
                &target.mac,
                proto_mode(target.mode),
                group.limits().call,
            )
            .await
            .map(|(monitor, _)| monitor)
            .map_err(|failed| failed.to_string())
    }

    /// The listener's loop for one room (ADR 0046). It reads the stream and
    /// the clock, feeds the machine, and carries out what the machine asks:
    /// the audio, the reconnects, the phrases, the alarm.
    async fn drive(
        self,
        run: u64,
        target: Target,
        begin: Begin,
        first: Option<Monitor>,
        mut stopped: oneshot::Receiver<()>,
    ) {
        let mut machine = Machine::new(target.name.clone(), begin, Instant::now());
        let mut stream = first;
        // The reconnect in flight, if any: it runs beside the stream, the stop
        // and the clock, so none of them waits for it (ADR 0046).
        let mut attempt: Option<JoinHandle<Result<Monitor, String>>> = None;
        let mut queue: VecDeque<Input> = VecDeque::new();
        if stream.is_some() {
            queue.push_back(Input::Started);
        }
        if let Some(live) = &self.inner.live {
            live.open();
        }
        let mut published: Option<(Link, Instant)> = None;
        let mut beat = interval(TICK);
        loop {
            while let Some(input) = queue.pop_front() {
                for action in machine.apply(input, Instant::now()) {
                    match action {
                        Action::Connect => {
                            stream = None;
                            self.reset_lane(run);
                            // One attempt at a time: a new one replaces the old.
                            abort_attempt(&mut attempt);
                            let player = self.clone();
                            let to = target.clone();
                            attempt = Some(tokio::spawn(async move { player.connect(&to).await }));
                        }
                        Action::Say(phrase) => self.say(phrase).await,
                        Action::Alarm => {
                            tracing::warn!(
                                "baby monitor: alarm, the link to {} is lost",
                                target.name
                            );
                            if self.owns(run) {
                                let _ = self
                                    .inner
                                    .brain
                                    .send(BrainInput::Monitor(Note::Alarm))
                                    .await;
                            }
                        }
                        Action::Stop => {
                            abort_attempt(&mut attempt);
                            self.end_quietly(
                                run,
                                "its baby monitor was turned off or the room is over",
                            )
                            .await;
                            return;
                        }
                    }
                }
                self.publish(&machine, &target, run, &mut published);
            }
            tokio::select! {
                _ = &mut stopped => queue.push_back(Input::Stop),
                done = attempt_done(&mut attempt) => {
                    attempt = None;
                    match done {
                        Ok(Ok(monitor)) => {
                            stream = Some(monitor);
                            queue.push_back(Input::Started);
                        }
                        Ok(Err(why)) => {
                            tracing::info!("baby monitor: {} can't be reached: {why}", target.name);
                            queue.push_back(Input::Broke);
                        }
                        Err(e) => {
                            tracing::warn!("baby monitor: the attempt to reach {} failed: {e}", target.name);
                            queue.push_back(Input::Broke);
                        }
                    }
                }
                read = next_of(&mut stream) => match read {
                    Ok(Some(message)) => self.heard(run, &message, &mut queue),
                    Ok(None) => {
                        stream = None;
                        tracing::info!("baby monitor: the stream from {} closed", target.name);
                        queue.push_back(Input::Broke);
                    }
                    Err(broke) => {
                        stream = None;
                        tracing::info!("baby monitor: the stream from {} broke: {}", target.name, broke.reason());
                        queue.push_back(Input::Broke);
                    }
                },
                _ = beat.tick() => {
                    if let Some(why) = self.keeps(&target) {
                        abort_attempt(&mut attempt);
                        self.end_quietly(run, why).await;
                        return;
                    }
                    queue.push_back(Input::Tick);
                }
            }
        }
    }

    /// One message of the stream, as the machine's input and the lane's.
    fn heard(&self, run: u64, message: &PeerMonitorMessage, queue: &mut VecDeque<Input>) {
        match &message.event {
            Some(Event::Heartbeat(beat)) => queue.push_back(Input::Heartbeat {
                muted: beat.muted,
                capture_ok: beat.capture_ok,
            }),
            Some(Event::Audio(bytes)) => {
                if let Some(live) = self.live_for(run) {
                    live.push(
                        bytes
                            .chunks_exact(2)
                            .map(|b| i16::from_le_bytes([b[0], b[1]]))
                            .collect(),
                    );
                }
                queue.push_back(Input::Chunk);
            }
            Some(Event::Gap(_)) => {
                self.reset_lane(run);
                queue.push_back(Input::Chunk);
            }
            Some(Event::Ended(end)) => queue.push_back(Input::Ended(end_of(end.reason.as_known()))),
            Some(Event::Started(_)) | None => {}
        }
    }

    /// The live lane, while `run` plays.
    fn live_for(&self, run: u64) -> Option<&Arc<dyn Lane>> {
        self.inner.live.as_ref().filter(|_| self.owns(run))
    }

    fn reset_lane(&self, run: u64) {
        if let Some(live) = self.live_for(run) {
            live.reset();
        }
    }

    /// Show the link on the baby monitor's state, once it changes.
    fn publish(
        &self,
        machine: &Machine,
        target: &Target,
        run: u64,
        published: &mut Option<(Link, Instant)>,
    ) {
        if !self.owns(run) {
            return;
        }
        let (link, since) = machine.link();
        if *published == Some((link, since)) {
            return;
        }
        if published.is_some_and(|(was, _)| was != link) {
            tracing::info!(
                "baby monitor: the link to {} is {}",
                target.name,
                link_word(link)
            );
        }
        *published = Some((link, since));
        self.inner.monitor.set_playing(Some(Playing {
            mac: target.mac.clone(),
            name: target.name.clone(),
            mode: target.mode,
            link,
            link_since: SystemTime::now(),
        }));
    }
}

impl Inner {
    /// Stop the speaker's live lane and the state of the room. The saved room
    /// goes too when `forget` is set.
    async fn release(&self, forget: bool) {
        if let Some(live) = &self.live {
            live.close();
        }
        self.monitor.set_playing(None);
        if forget && let Err(e) = self.group.service().set_room(None).await {
            tracing::warn!("baby monitor: couldn't forget the room: {}", e.sentence());
        }
    }
}

/// The reconnect in flight, once it is done; pending while there is none.
async fn attempt_done(
    attempt: &mut Option<JoinHandle<Result<Monitor, String>>>,
) -> Result<Result<Monitor, String>, JoinError> {
    match attempt {
        Some(handle) => handle.await,
        None => std::future::pending().await,
    }
}

/// Drop the reconnect in flight, if any: the run is over, or a newer attempt
/// replaces it.
fn abort_attempt(attempt: &mut Option<JoinHandle<Result<Monitor, String>>>) {
    if let Some(handle) = attempt.take() {
        handle.abort();
    }
}

/// The next message of the stream, or pending while there is none.
async fn next_of(stream: &mut Option<Monitor>) -> Result<Option<PeerMonitorMessage>, Broke> {
    match stream {
        Some(monitor) => monitor.next().await,
        None => std::future::pending().await,
    }
}

fn end_of(reason: Option<PeerMonitorEndReason>) -> End {
    match reason {
        Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_TURNED_OFF) => End::TurnedOff,
        Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_RESTARTING) => End::Restarting,
        Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_REMOVED) => End::Removed,
        Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_GROUP_OFF) => End::GroupOff,
        Some(PeerMonitorEndReason::PEER_MONITOR_END_REASON_MODE) => End::Mode,
        _ => End::Unspecified,
    }
}

fn link_word(link: Link) -> &'static str {
    match link {
        Link::Connecting => "down, reconnecting",
        Link::Connected => "working",
        Link::Muted => "working, and its microphones are off",
        Link::Lost => "lost",
    }
}

/// The mode as the stream asks it.
pub fn proto_mode(mode: Mode) -> BabyMonitorMode {
    match mode {
        Mode::OnNoise => BabyMonitorMode::BABY_MONITOR_MODE_ON_NOISE,
        Mode::Always => BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS,
    }
}

/// The mode a request names, if it names one.
pub fn from_proto(mode: BabyMonitorMode) -> Option<Mode> {
    match mode {
        BabyMonitorMode::BABY_MONITOR_MODE_ON_NOISE => Some(Mode::OnNoise),
        BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS => Some(Mode::Always),
        _ => None,
    }
}

fn refuse(text: impl Into<String>) -> Refusal {
    Refusal::Precondition(text.into())
}

/// Why the first attempt failed, for the owner.
fn failure(name: &str, failed: Failed) -> String {
    match failed {
        Failed::Refused(e) => e
            .message
            .unwrap_or_else(|| format!("{name} refused the baby monitor.")),
        _ => format!(
            "{name} didn't answer. Check that it is on and on the same network, then try again."
        ),
    }
}
